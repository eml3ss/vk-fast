use super::*;

struct Player {
    ctx: Context,
    time: f64,
    frame: f64,
}

impl Player {
    fn new(frame: f64) -> Self {
        Self {
            ctx: Context::default(),
            time: 1.0,
            frame,
        }
    }

    fn at(&mut self, volume: f32) -> Pose {
        self.time += self.frame;
        let input = egui::RawInput {
            time: Some(self.time),
            ..Default::default()
        };
        let mut shown = None;
        let mut output = self.ctx.run_ui(input, |ui| {
            shown = Some(icon(ui.ctx(), Id::new("speaker"), volume));
        });
        output.textures_delta.clear();
        match shown.unwrap() {
            Icon::Speaker(pose) => pose,
            Icon::Volume(waves) => Pose::standing(waves),
            _ => Pose::MUTED,
        }
    }

    /// All poses until it stands, no longer than half a second.
    fn way(&mut self, volume: f32) -> Vec<Pose> {
        let poses: Vec<Pose> = (0..(0.5 / self.frame) as usize)
            .map(|_| self.at(volume))
            .collect();
        assert!(!self.moves());
        assert_eq!(poses[poses.len() - 1], Pose::of(volume));
        poses
    }

    fn moves(&self) -> bool {
        self.ctx
            .data(|data| data.get_temp::<Speaker>(Id::new("speaker")))
            .unwrap()
            .moving
    }
}

/// The first frame in which it is so.
fn first(poses: &[Pose], so: impl Fn(&Pose) -> bool) -> usize {
    poses.iter().position(so).expect("it never is")
}

#[test]
fn muting_takes_the_waves_in_and_then_draws_the_cross() {
    let mut player = Player::new(1.0 / 120.0);
    assert_eq!(player.at(0.8), Pose::standing(2), "it starts standing");
    let muting = player.way(0.0);
    assert_eq!(muting[0], Pose::standing(2), "the click does not move it");
    let half = |index: usize| first(&muting, |pose| pose.waves[index] < 0.5);
    let cross = first(&muting, |pose| pose.cross > 0.0);
    assert!(half(1) < half(0) && half(0) <= cross + 1);
    for pair in muting.windows(2) {
        assert!(pair[1].cross >= pair[0].cross);
        assert!((0..2).all(|wave| pair[1].waves[wave] <= pair[0].waves[wave]));
        assert!(pair[1].cross - pair[0].cross < 0.06, "in small steps");
    }
    let unmuting = player.way(0.8);
    let gone = first(&unmuting, |pose| pose.cross < 0.5);
    let half = |index: usize| first(&unmuting, |pose| pose.waves[index] > 0.5);
    assert!(gone < half(0) && half(0) < half(1));
}

#[test]
fn waves_lean_out_when_it_gets_louder_and_in_when_quieter() {
    let mut player = Player::new(1.0 / 120.0);
    player.at(0.6);
    // One press of the arrow key: no wave more, but it is seen.
    let louder = player.way(0.65);
    let most = louder.iter().map(|pose| pose.lean).fold(0.0, f32::max);
    assert!((0.5..=LEAN).contains(&most), "{most}");
    assert!(louder.iter().all(|pose| pose.lean >= 0.0));
    assert!(louder.iter().all(|pose| pose.waves == [1.0; 2]));
    let quieter = player.way(0.55);
    let most = quieter.iter().map(|pose| pose.lean).fold(0.0, f32::min);
    assert!((-LEAN..=-0.5).contains(&most), "{most}");
    // However large the change, it moves by a part of a pixel at a time.
    for poses in [louder, quieter, player.way(1.0), player.way(0.0)] {
        for pair in poses.windows(2) {
            assert!((pair[1].lean - pair[0].lean).abs() < 0.3, "{pair:?}");
        }
    }
}

#[test]
fn a_change_on_the_way_turns_it_from_where_it_is() {
    let mut player = Player::new(1.0 / 120.0);
    player.at(1.0);
    let mut before = player.at(0.0);
    for _ in 0..30 {
        before = player.at(0.0);
    }
    assert!(before.cross > 0.1 && before.cross < 0.9);
    for pose in player.way(1.0) {
        assert!((pose.cross - before.cross).abs() < 0.06);
        assert!((0..2).all(|wave| (pose.waves[wave] - before.waves[wave]).abs() < 0.25));
        before = pose;
    }
}

#[test]
fn slow_frames_end_where_quick_ones_do() {
    let after = |frame: f64| {
        let mut player = Player::new(frame);
        player.at(1.0);
        player.at(0.0);
        for _ in 0..(0.2 / frame).round() as usize {
            player.at(0.0);
        }
        player.at(0.0)
    };
    let quick = after(1.0 / 240.0);
    let slow = after(1.0 / 20.0);
    // One more frame each, so not quite the same moment.
    assert!((quick.cross - slow.cross).abs() < 0.3, "{quick:?} {slow:?}");
    assert_eq!(quick.waves[1], slow.waves[1]);
}

#[test]
fn a_place_that_was_not_drawn_stands_at_once() {
    let mut player = Player::new(1.0 / 60.0);
    player.at(1.0);
    let mut output = player.ctx.run_ui(egui::RawInput::default(), |_| {});
    output.textures_delta.clear();
    assert_eq!(player.at(0.0), Pose::MUTED);
    assert!(!player.moves());
    assert_eq!(player.at(f32::NAN), Pose::MUTED);
}
