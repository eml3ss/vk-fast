// SPDX-License-Identifier: GPL-3.0-only
import AVFAudio
import MediaPlayer
import UIKit

/// The system's side of playback: the audio session, the lock screen,
/// Control Center, the Dynamic Island and the buttons of headphones.
@MainActor
final class SystemControls {
    static let shared = SystemControls()

    private var artwork: (address: String, picture: MPMediaItemArtwork)?
    private var loading: String?
    /// Paused by a call or another application, and not by the listener.
    private var interrupted = false

    func start() {
        let session = AVAudioSession.sharedInstance()
        do {
            try session.setCategory(.playback, mode: .default, policy: .longFormAudio)
        } catch {
            try? session.setCategory(.playback)
        }
        let center = NotificationCenter.default
        center.addObserver(
            forName: .playbackChanged, object: nil, queue: .main
        ) { [weak self] _ in MainActor.assumeIsolated { self?.show() } }
        center.addObserver(
            forName: AVAudioSession.interruptionNotification, object: session, queue: .main
        ) { [weak self] note in
            let kind = (note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt)
                .flatMap(AVAudioSession.InterruptionType.init)
            let options = AVAudioSession.InterruptionOptions(
                rawValue: note.userInfo?[AVAudioSessionInterruptionOptionKey] as? UInt ?? 0)
            MainActor.assumeIsolated { self?.interrupted(kind, options) }
        }
        center.addObserver(
            forName: AVAudioSession.routeChangeNotification, object: session, queue: .main
        ) { note in
            let reason = (note.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt)
                .flatMap(AVAudioSession.RouteChangeReason.init)
            // Headphones pulled out: the music does not go on aloud.
            if reason == .oldDeviceUnavailable {
                MainActor.assumeIsolated { Store.shared.core.pause() }
            }
        }
        listen()
    }

    /// Takes the sound before something starts to play.
    func activate() {
        do { try AVAudioSession.sharedInstance().setActive(true) } catch {
            NSLog("audio session: %ld", (error as NSError).code)
        }
    }

    private func interrupted(
        _ kind: AVAudioSession.InterruptionType?, _ options: AVAudioSession.InterruptionOptions
    ) {
        let store = Store.shared
        switch kind {
        case .began:
            interrupted = store.now.status == .playing || store.now.status == .loading
            store.core.pause()
        case .ended:
            if interrupted, options.contains(.shouldResume) {
                activate()
                store.core.resume()
            }
            interrupted = false
        default: break
        }
    }

    private func listen() {
        let commands = MPRemoteCommandCenter.shared()
        func on(
            _ command: MPRemoteCommand, _ act: @escaping @MainActor (MPRemoteCommandEvent) -> Void
        ) {
            command.isEnabled = true
            command.addTarget { @Sendable event in
                guard Thread.isMainThread else {
                    DispatchQueue.main.async { act(event) }
                    return .success
                }
                MainActor.assumeIsolated { act(event) }
                return .success
            }
        }
        on(commands.playCommand) { [weak self] _ in
            self?.activate()
            Store.shared.core.resume()
        }
        on(commands.pauseCommand) { _ in Store.shared.core.pause() }
        on(commands.togglePlayPauseCommand) { [weak self] _ in
            self?.activate()
            Store.shared.toggle()
        }
        on(commands.nextTrackCommand) { _ in Store.shared.core.next() }
        on(commands.previousTrackCommand) { _ in Store.shared.core.previous() }
        on(commands.changePlaybackPositionCommand) { event in
            if let event = event as? MPChangePlaybackPositionCommandEvent {
                Store.shared.core.seek(position: event.positionTime)
            }
        }
        commands.likeCommand.localizedTitle = say("Нравится", "Like")
        on(commands.likeCommand) { _ in Store.shared.toggleLike(over: nil) }
    }

    private func show() {
        let now = Store.shared.now
        let center = MPNowPlayingInfoCenter.default()
        guard let song = now.song else {
            center.nowPlayingInfo = nil
            center.playbackState = .stopped
            return
        }
        let plays = now.status == .playing
        var info: [String: Any] = [
            MPMediaItemPropertyTitle: song.title,
            MPMediaItemPropertyArtist: song.artist,
            MPMediaItemPropertyPlaybackDuration: Double(song.seconds),
            MPNowPlayingInfoPropertyElapsedPlaybackTime: now.position,
            MPNowPlayingInfoPropertyPlaybackRate: plays ? 1.0 : 0.0,
            MPNowPlayingInfoPropertyDefaultPlaybackRate: 1.0,
        ]
        if let artwork, artwork.address == song.coverUrl {
            info[MPMediaItemPropertyArtwork] = artwork.picture
        } else if let address = song.coverUrl {
            loadArtwork(address)
        }
        center.nowPlayingInfo = info
        center.playbackState = plays ? .playing : .paused
        MPRemoteCommandCenter.shared().likeCommand.isActive = song.liked
    }

    private func loadArtwork(_ address: String) {
        guard loading != address else { return }
        loading = address
        Task {
            let image = await Pictures.shared.load(address, side: 320)
            guard loading == address else { return }
            loading = nil
            guard let image else { return }
            artwork = (address, Self.artwork(image))
            show()
        }
    }

    /// The system asks for the picture on a thread of its own.
    nonisolated private static func artwork(_ image: UIImage) -> MPMediaItemArtwork {
        MPMediaItemArtwork(boundsSize: image.size) { _ in image }
    }
}
