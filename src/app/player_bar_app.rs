use super::*;

impl MusicApp {
    pub(super) fn player_bar(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let ctx = ui.ctx().clone();
        ui.spacing_mut().item_spacing.y = 4.0;
        let snapshot = self.playback_snapshot();
        let active = self.shows_pause();
        let ready = self.playback_ready()
            && (self.playing.is_some()
                || !self.view_tracks().is_empty()
                || self.play_order.has_added());
        let track = self.playing.as_ref().or_else(|| {
            self.library
                .tracks
                .iter()
                .find(|track| Some(track.key()) == self.selected)
        });
        let duration = track.map_or(0, |track| track.duration);
        let time_key = track.map(Track::key);
        let time_slots = match self.time_slots {
            Some(slots) if slots.key == time_key && slots.duration == duration => slots,
            _ => {
                let slots = PlayerTimeSlots {
                    key: time_key,
                    duration,
                    width: time_slot_width(
                        ui,
                        if duration == 0 {
                            snapshot.position.ceil() as u32
                        } else {
                            duration
                        },
                    ),
                };
                self.time_slots = Some(slots);
                slots
            }
        };
        let title_track = track.cloned();
        let sound = track
            .filter(|track| {
                self.show_bitrate && self.playing.as_ref().map(Track::key) == Some(track.key())
            })
            .and_then(|track| crate::audio::playback::sound(self.cache_key(track)?));
        let bitrate_label = sound.as_ref().and_then(sound_info_app::label);
        let sound_route = sound.and_then(|_| self.sound_output.route());
        let mut sound_looked_at = false;
        let has_track = track.is_some();
        // "Remove from playlist" works while the track's own playlist is open.
        use crate::ui::track_buttons::Button as TrackButton;
        let chosen = self.track_buttons_player;
        let player_buttons = chosen
            .for_track(track.is_some_and(crate::audio::local_music::is_local))
            .with(
                TrackButton::RemoveFromPlaylist,
                chosen.has(TrackButton::RemoveFromPlaylist)
                    && track.is_some_and(|track| self.removable_playlist(track).is_some()),
            );
        let track_key = track.map(Track::key);
        let artists = track.map_or_else(Vec::new, |track| track.artists.clone());
        let album = track.and_then(|track| track.album.clone());
        let mut metadata_action = None;
        let cover_url = track.and_then(|track| {
            crate::covers::cover_lookup::cover(track).map(std::borrow::Cow::into_owned)
        });
        let title = track.map_or_else(
            || t("Выберите трек", "Choose a track").to_owned(),
            |track| track.display_title().into_owned(),
        );
        let artist = track
            .map_or(
                t(
                    "Нажмите на трек в библиотеке",
                    "Click a track in your library",
                ),
                |track| track.artist.as_str(),
            )
            .to_owned();
        let (body, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 80.0), Sense::hover());
        let seek_row = player_seek_rect(body, self.compact_seek_bar, time_slots.width);
        let panel_top = body.top() - f32::from(PLAYER_PADDING_Y);
        // Halfway between the panel's top and the bar's, on a whole pixel.
        let bar_top = seek_row.center().y - seek_bar::TRACK_HEIGHT * 0.5;
        let pixel = ui.pixels_per_point();
        let middle = ((panel_top + bar_top) * 0.5 * pixel).round() / pixel;
        let row = egui::Rect::from_center_size(
            egui::pos2(body.center().x, middle),
            egui::vec2(body.width(), 44.0),
        );
        let transport = egui::Rect::from_center_size(
            row.center(),
            egui::vec2(PLAYER_TRANSPORT_WIDTH, row.height()),
        );
        let side_row = if self.compact_seek_bar {
            egui::Rect::from_center_size(body.center(), egui::vec2(body.width(), 64.0))
        } else {
            row
        };
        let artwork_size = if self.compact_seek_bar { 64.0 } else { 40.0 };
        let title_font = egui::FontId::new(14.0, theme::semibold());
        let artist_font = egui::TextStyle::Small.resolve(ui.style());
        let (title_line_height, artist_line_height) = ui.fonts_mut(|fonts| {
            (
                fonts.row_height(&title_font).max(22.0),
                fonts.row_height(&artist_font).max(16.0),
            )
        });
        let metadata_height = title_line_height + artist_line_height + 2.0;
        let metadata_right = if self.compact_seek_bar {
            seek_row.left().min(transport.left()) - PLAYER_COLUMN_GAP
        } else {
            transport.left() - PLAYER_COLUMN_GAP
        };
        let metadata = egui::Rect::from_min_max(
            side_row.min,
            egui::pos2(metadata_right.max(side_row.left()), side_row.bottom()),
        );
        let mut menu_areas = Vec::with_capacity(2);
        let mut menu_target = None;
        let mut artwork_rect = None;
        let mut cover_fullscreen = None;
        let metadata_response = ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt("player-metadata")
                .max_rect(metadata)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(metadata));
                // While the cover flies back from fullscreen lyrics, its
                // place waits for it.
                let artwork = if self
                    .cover_flight
                    .hides_home_cover(crate::ui::cover_flight::Home::Player)
                {
                    ui.allocate_exact_size(egui::vec2(artwork_size, artwork_size), Sense::hover())
                        .1
                } else {
                    self.covers.show(ui, cover_url.as_deref(), artwork_size)
                };
                self.cover_flight.saw_player(ui.ctx(), artwork.rect);
                if self.cover_opens_fullscreen && has_track {
                    artwork_rect = Some(artwork.rect);
                    let fullscreen = self.lyrics.fullscreen;
                    let response = ui
                        .interact(
                            artwork.rect,
                            ui.id().with("player-fullscreen"),
                            Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(if fullscreen {
                            t("Выйти из полноэкранного режима", "Exit fullscreen")
                        } else {
                            t("На весь экран", "Fullscreen lyrics")
                        });
                    if response.hovered() {
                        // The lyrics panel's own fullscreen icon, in the
                        // accent of the seek bar's played part.
                        crate::ui::home_ui::cover_icon_in(
                            ui.painter(),
                            artwork.rect,
                            if fullscreen {
                                Icon::Collapse
                            } else {
                                Icon::Expand
                            },
                            theme::accent(),
                        );
                    }
                    if response.clicked() {
                        cover_fullscreen = Some(!fullscreen);
                    }
                } else if let Some(album) = &album {
                    artwork_rect = Some(artwork.rect);
                    let response = ui
                        .interact(artwork.rect, ui.id().with("player-album"), Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(language.text("Открыть альбом", "Open album"));
                    if response.clicked() {
                        metadata_action = Some(TrackAction::Album(album.clone()));
                    }
                }
                let cover_gap = ui.spacing().item_spacing.x;
                let heart_gap = 10.0;
                let action_gap = 6.0;
                // Many buttons in a narrow window leave the title 60 px.
                let player_buttons = player_buttons.fitting(
                    self.track_button_order,
                    metadata.width() - artwork_size - cover_gap - heart_gap - 60.0 + action_gap,
                );
                let shown = player_buttons.count() as f32;
                let actions_width = (shown * 22.0 + (shown - 1.0).max(0.0) * action_gap).max(0.0);
                let max_text_width = (metadata.width()
                    - artwork_size
                    - cover_gap
                    - if has_track {
                        actions_width + heart_gap
                    } else {
                        0.0
                    })
                .max(0.0);
                let title_job = title_track.as_ref().map_or_else(
                    || {
                        egui::text::LayoutJob::simple_singleline(
                            title.clone(),
                            title_font.clone(),
                            ui.visuals().text_color(),
                        )
                    },
                    |track| {
                        theme::track_title(track, ui.visuals().text_color(), title_font.clone())
                    },
                );
                let title_width = ui.painter().layout_job(title_job.clone()).size().x;
                // The playing track's codec and bitrate after its title, on
                // the title's baseline; the title gives way to it.
                let bitrate = bitrate_label.as_ref().map(|label| {
                    ui.painter().layout_no_wrap(
                        label.clone(),
                        egui::FontId::new(BITRATE_PILL_FONT, theme::semibold()),
                        theme::muted(),
                    )
                });
                let bitrate_width = bitrate
                    .as_ref()
                    .map_or(0.0, |galley| bitrate_pill_width(galley) + 6.0);
                let artist_width = ui.fonts_mut(|fonts| {
                    let mut width = |text: &str| {
                        fonts
                            .layout_no_wrap(text.to_owned(), artist_font.clone(), theme::muted())
                            .size()
                            .x
                    };
                    if artists.is_empty() {
                        width(&artist)
                    } else {
                        let separator = width(", ");
                        artists
                            .iter()
                            .map(|artist| width(&artist.name))
                            .sum::<f32>()
                            + separator * artists.len().saturating_sub(1) as f32
                    }
                });
                let artist_badge =
                    theme::explicit_badge(ui.ctx(), title_track.as_ref(), artist_font.size);
                let artist_width =
                    artist_width + artist_badge.map_or(0.0, |size| size + theme::EXPLICIT_GAP);
                let text_width = (title_width + bitrate_width)
                    .max(artist_width)
                    .ceil()
                    .min(max_text_width);
                ui.spacing_mut().item_spacing.x = heart_gap;
                ui.allocate_ui_with_layout(
                    egui::vec2(text_width, metadata_height),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.allocate_ui_with_layout(
                            egui::vec2(ui.available_width(), title_line_height),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let width = title_width
                                    .min((ui.available_width() - bitrate_width).max(0.0));
                                // Not `add_sized`: it centres a cut title,
                                // which is narrower than its place.
                                let title_response = ui
                                    .allocate_ui_with_layout(
                                        egui::vec2(width, title_line_height),
                                        Layout::left_to_right(Align::Center),
                                        |ui| {
                                            ui.add(
                                                egui::Label::new(title_job.clone())
                                                    .truncate()
                                                    .selectable(false)
                                                    .sense(if has_track {
                                                        Sense::click()
                                                    } else {
                                                        Sense::hover()
                                                    }),
                                            )
                                        },
                                    )
                                    .inner;
                                menu_areas.push(title_response.rect);
                                if let Some(galley) = bitrate.clone() {
                                    let (rect, response) = ui.allocate_exact_size(
                                        egui::vec2(bitrate_pill_width(&galley), title_line_height),
                                        Sense::hover(),
                                    );
                                    // Centred on the title's letters, where
                                    // they are drawn: on whole pixels.
                                    let title_galley = ui.painter().layout_job(title_job.clone());
                                    let baseline = title_galley.rows.first().map_or(
                                        title_galley.size().y,
                                        |row| {
                                            row.pos.y
                                                + row
                                                    .glyphs
                                                    .first()
                                                    .map_or(row.height(), |glyph| glyph.pos.y)
                                        },
                                    );
                                    let title_top = title_response.rect.center().y
                                        - title_galley.size().y * 0.5;
                                    let pixels = ui.pixels_per_point();
                                    let baseline =
                                        ((title_top + baseline) * pixels).round() / pixels;
                                    let middle = baseline - title_font.size * INTER_MIDDLE;
                                    paint_bitrate_pill(
                                        ui.painter(),
                                        egui::pos2(rect.left(), middle),
                                        galley,
                                        ui.visuals().widgets.inactive.bg_fill,
                                    );
                                    sound_looked_at = response.hovered();
                                    if let Some(sound) = &sound {
                                        response.on_hover_ui(|ui| {
                                            sound_info_app::details(
                                                ui,
                                                language,
                                                sound,
                                                sound_route.as_deref(),
                                            );
                                        });
                                    }
                                }
                                if track_key.is_some()
                                    && title_response
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .on_hover_text(t(
                                            "Открыть альбом / сингл",
                                            "Open album / single",
                                        ))
                                        .clicked()
                                {
                                    metadata_action = Some(album.as_ref().map_or_else(
                                        || TrackAction::FindTitle(title.clone()),
                                        |album| TrackAction::Album(album.clone()),
                                    ));
                                }
                            },
                        );
                        menu_areas.push(egui::Rect::from_min_size(
                            ui.cursor().min,
                            egui::vec2(
                                artist_width.min(ui.available_width().max(0.0)),
                                artist_line_height,
                            ),
                        ));
                        if has_track {
                            let (clicked, secondary) = theme::badged_line(ui, artist_badge, |ui| {
                                detail_ui::artist_links_clicks(
                                    ui,
                                    &artists,
                                    &artist,
                                    artist_font.clone(),
                                )
                            });
                            if let Some(artist) = clicked {
                                metadata_action = Some(TrackAction::Artist(artist));
                            }
                            if let Some(artist) = secondary {
                                menu_target = Some(track_menu::Target::Artist(artist));
                            }
                        } else {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&artist)
                                        .font(artist_font.clone())
                                        .color(theme::muted()),
                                )
                                .truncate()
                                .selectable(false),
                            );
                        }
                    },
                );
                if let Some(track) = &title_track {
                    let (slot, _) = ui.allocate_exact_size(
                        egui::vec2(actions_width, metadata_height),
                        Sense::hover(),
                    );
                    let middle = (title_line_height * 0.5
                        + title_line_height
                        + 2.0
                        + artist_line_height * 0.5)
                        * 0.5;
                    let actions = egui::Rect::from_center_size(
                        egui::pos2(slot.center().x, slot.top() + middle),
                        egui::vec2(actions_width, 22.0),
                    );
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .id_salt("player-track-actions")
                            .max_rect(actions)
                            .layout(Layout::left_to_right(Align::Center)),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = action_gap;
                            for button in self.track_button_order {
                                if player_buttons.has(button)
                                    && let (_, Some(action)) = self.track_button(ui, track, button)
                                {
                                    metadata_action = Some(action);
                                }
                            }
                        },
                    );
                }
            },
        );
        if let Some(track) = &title_track
            && let Some(action) = self.track_popup_in(
                ui,
                &metadata_response.response,
                &menu_areas,
                track,
                menu_target,
            )
        {
            metadata_action = Some(action);
        }
        if sound_looked_at {
            self.sound_output.refresh(&ctx);
        }
        if let Some(action) = metadata_action {
            self.handle_track_action(&ctx, action);
        }
        if let Some(fullscreen) = cover_fullscreen {
            // From the player's cover, and back to it.
            self.set_lyrics_fullscreen_from(
                &ctx,
                fullscreen,
                Some(crate::ui::cover_flight::Home::Player),
            );
        }
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt("player-transport")
                .max_rect(transport)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                self.shuffle_button(ui, ready, 38.0);
                let previous = icons::compact_button(
                    ui,
                    Icon::Previous,
                    t("Предыдущий трек", "Previous track"),
                    ready && (self.playing.is_some() || self.adjacent_track(false).is_some()),
                    false,
                );
                release_pointer_focus(&previous);
                if previous.clicked() {
                    self.previous_track(&ctx);
                }
                let play = icons::compact_button(
                    ui,
                    if active { Icon::Pause } else { Icon::Play },
                    if active {
                        t("Пауза", "Pause")
                    } else {
                        t("Воспроизвести", "Play")
                    },
                    // Also while the link is asked for: the press is kept.
                    ready,
                    true,
                );
                release_pointer_focus(&play);
                if play.clicked() {
                    self.toggle_playback(&ctx);
                }
                let next = icons::compact_button(
                    ui,
                    Icon::Next,
                    t("Следующий трек", "Next track"),
                    ready && self.next_available(),
                    false,
                );
                release_pointer_focus(&next);
                if next.clicked() {
                    self.next_track(&ctx);
                }
                self.repeat_button(ui, ready, 38.0);
            },
        );
        // The other devices have a button only while they are wanted.
        let devices = if self.remote.enabled() { 36.0 } else { 0.0 };
        let wanted = side_row.right() - 288.0 - devices;
        let volume_left = if self.compact_seek_bar {
            wanted.max(seek_row.right() + PLAYER_COLUMN_GAP)
        } else {
            wanted.max(transport.right() + PLAYER_COLUMN_GAP)
        };
        let volume_rect = egui::Rect::from_min_max(
            egui::pos2(volume_left.min(side_row.right()), side_row.top()),
            side_row.max,
        );
        let mut buttons_left = side_row.right();
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt("player-volume")
                .max_rect(volume_rect)
                .layout(Layout::right_to_left(Align::Center)),
            |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(volume_rect));
                ui.spacing_mut().item_spacing.x = 4.0;
                let mut volume = snapshot.volume;
                let volume_width = (volume_rect.width() - 160.0 - devices).clamp(17.0, 120.0);
                let has_volume = self.has_volume();
                let label = t("Громкость", "Volume");
                let response = if has_volume {
                    seek_bar::volume(ui, &mut volume, volume_width, label)
                } else {
                    ui.add_enabled_ui(false, |ui| {
                        seek_bar::volume(ui, &mut volume, volume_width, label)
                    })
                    .inner
                };
                if response.changed() {
                    self.set_volume(volume);
                }
                release_pointer_focus(&response);
                response.on_hover_text(if self.volume_save_failed {
                    t(
                        "Не удалось сохранить громкость",
                        "Could not save the volume",
                    )
                    .into()
                } else {
                    format!("{}: {:.0}%", t("Громкость", "Volume"), volume * 100.0)
                });
                let mute = icons::toggle_button_sized(
                    ui,
                    crate::ui::speaker::icon(&ctx, egui::Id::new("player-speaker"), volume),
                    if volume > 0.0 {
                        t("Выключить звук", "Mute")
                    } else {
                        t("Включить звук", "Unmute")
                    },
                    has_volume,
                    false,
                    32.0,
                );
                release_pointer_focus(&mute);
                if mute.clicked() {
                    self.toggle_mute();
                }
                if devices > 0.0 {
                    self.devices_button(ui);
                }
                let queue = icons::toggle_button_sized(
                    ui,
                    Icon::Queue,
                    t("Очередь", "Queue"),
                    true,
                    self.queue_ui.open,
                    32.0,
                );
                release_pointer_focus(&queue);
                crate::ui::queue_flight::note_target(&ctx, queue.rect);
                if queue.clicked() {
                    self.toggle_queue(&ctx);
                }
                let lyrics = icons::toggle_button_sized(
                    ui,
                    Icon::Lyrics,
                    t("Текст", "Lyrics"),
                    true,
                    self.lyrics.active && self.lyrics.open,
                    32.0,
                );
                release_pointer_focus(&lyrics);
                buttons_left = lyrics.rect.left();
                if lyrics.clicked() {
                    self.toggle_lyrics(&ctx);
                }
                // Not over fullscreen lyrics: the window is theirs.
                if !self.lyrics.fullscreen {
                    let mini = icons::toggle_button_sized(
                        ui,
                        Icon::MiniPlayer,
                        t("Мини-плеер", "Mini player"),
                        true,
                        false,
                        32.0,
                    );
                    release_pointer_focus(&mini);
                    buttons_left = mini.rect.left();
                    if mini.clicked() {
                        self.set_mini_player(&ctx, true);
                    }
                }
            },
        );
        // Under the buttons, in line with the seek bar and as far right as the
        // volume goes; beside them where the seek bar takes the whole width.
        let room = if self.compact_seek_bar {
            egui::Rect::from_x_y_ranges(
                seek_row.right() + PLAYER_COLUMN_GAP..=side_row.right() - 8.0,
                seek_row.y_range(),
            )
        } else {
            egui::Rect::from_x_y_ranges(
                transport.right() + PLAYER_COLUMN_GAP..=buttons_left - 8.0,
                side_row.y_range(),
            )
        };
        self.elsewhere_pill(ui, room);
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt("player-position")
                .max_rect(seek_row)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                let gap = PLAYER_TIME_GAP;
                let elapsed_rect = egui::Rect::from_min_size(
                    seek_row.min,
                    egui::vec2(time_slots.width, seek_row.height()),
                );
                let duration_rect = egui::Rect::from_min_max(
                    egui::pos2(seek_row.right() - time_slots.width, seek_row.top()),
                    seek_row.max,
                );
                let control_rect = egui::Rect::from_min_max(
                    egui::pos2(elapsed_rect.right() + gap, seek_row.top()),
                    egui::pos2(duration_rect.left() - gap, seek_row.bottom()),
                );
                let position = self.seek_control(ui, control_rect, duration);
                self.paint_times(
                    ui,
                    (elapsed_rect, duration_rect),
                    (egui::Align2::RIGHT_CENTER, egui::Align2::LEFT_CENTER),
                    position,
                    duration,
                );
            },
        );
        if let Some(error) = &self.playback_error {
            ui.colored_label(theme::error(), error.message(language));
        } else if let PlaybackState::Failed(error) = &snapshot.state {
            ui.colored_label(
                theme::error(),
                UiError::Playback(error.clone()).message(language),
            );
        } else if self.demo {
            ui.label(
                RichText::new(t(
                    "Демо: вымышленные треки без аудио",
                    "Demo: sample tracks without audio",
                ))
                .small()
                .color(theme::muted()),
            );
        }
        // In the player only the cover, the title and the artists are links
        // with a hand; buttons and sliders keep the arrow. Menus opened over
        // the bar are another layer and keep their own cursor.
        // The whole bar with its padding: egui takes a widget as hovered a
        // few points past its edge, so the seek bar reaches into the padding.
        let bar = egui::Rect::from_min_max(
            egui::pos2(body.left() - 16.0, panel_top),
            body.max + egui::vec2(16.0, f32::from(PLAYER_PADDING_Y)),
        );
        if let Some(pointer) = ctx.pointer_hover_pos()
            && bar.contains(pointer)
            && ctx.layer_id_at(pointer) == Some(ui.layer_id())
            && !menu_areas
                .iter()
                .chain(artwork_rect.iter())
                .any(|area| area.contains(pointer))
            && ctx.output(|output| output.cursor_icon) == egui::CursorIcon::PointingHand
        {
            ctx.set_cursor_icon(egui::CursorIcon::Default);
        }
    }

    pub(super) fn shuffle_button(&mut self, ui: &mut egui::Ui, enabled: bool, size: f32) {
        let on = self.play_order.shuffle();
        let label = if on {
            self.language.text("Перемешивание: вкл.", "Shuffle: on")
        } else {
            self.language.text("Перемешивание: выкл.", "Shuffle: off")
        };
        let response = icons::toggle_button_sized(ui, Icon::Shuffle, label, enabled, on, size);
        release_pointer_focus(&response);
        if response.clicked() {
            self.toggle_shuffle();
        }
    }

    pub(super) fn repeat_button(&mut self, ui: &mut egui::Ui, enabled: bool, size: f32) {
        let t = |ru, en| self.language.text(ru, en);
        let repeat = self.play_order.repeat();
        let label = match repeat {
            RepeatMode::Off => t("Повтор: выключен", "Loop: off"),
            RepeatMode::All => t("Повтор очереди", "Loop: queue"),
            RepeatMode::One => t("Повтор трека", "Loop: track"),
        };
        let icon = if repeat == RepeatMode::One {
            Icon::LoopOne
        } else {
            Icon::Loop
        };
        let on = repeat != RepeatMode::Off;
        let response = icons::toggle_button_sized(ui, icon, label, enabled, on, size);
        release_pointer_focus(&response);
        if response.clicked() {
            self.play_order.cycle_repeat();
            self.save_playback_modes();
        }
    }

    /// The playing track's seek bar in `control_rect`; returns the position
    /// to show beside it, the one being dragged to included.
    pub(super) fn seek_control(
        &mut self,
        ui: &mut egui::Ui,
        control_rect: egui::Rect,
        duration: u32,
    ) -> f64 {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let snapshot = self.playback_snapshot();
        let resolving = self.playback_pending.is_some();
        let mut position = bounded_track_position(
            if duration == 0 {
                snapshot.position
            } else {
                self.seek_position.unwrap_or(snapshot.position)
            },
            duration,
        );
        // An unknown total has no meaningful progress fraction. Keep
        // its committed time visible without filling the disabled bar.
        let mut progress = if duration == 0 { 0.0 } else { position };
        let can_seek = self.playing.is_some()
            && !resolving
            && duration > 0
            && matches!(
                &snapshot.state,
                PlaybackState::Playing
                    | PlaybackState::Paused
                    | PlaybackState::Loading
                    | PlaybackState::Ended
            );
        // Fetching the link, or buffering from VK before the first
        // sound; a track the cache keeps whole loads from disk.
        let paused_buffering = snapshot.state == PlaybackState::Paused
            && !self.playing_offline
            && self.resume_position.is_none()
            && snapshot.buffered_until <= snapshot.position + 0.05;
        let waiting = waits_on_network(
            self.playing.is_some(),
            resolving,
            &snapshot.state,
            self.playing_offline,
        ) || (self.playing.is_some() && paused_buffering);
        let now = ui.input(|input| input.time);
        let since = if waiting {
            *self.loading_since.get_or_insert(now)
        } else {
            self.loading_since = None;
            now
        };
        let loading = waiting && now - since >= LOADING_GLOW_DELAY;
        if waiting && !loading {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(
                    (LOADING_GLOW_DELAY - (now - since)).max(0.0),
                ));
        }
        self.seek_pixels = control_rect.width() * ui.ctx().pixels_per_point();
        let response = ui
            .scope_builder(
                egui::UiBuilder::new()
                    .id_salt(("seek-control", self.playing.as_ref().map(Track::key)))
                    .max_rect(control_rect)
                    .layout(Layout::left_to_right(Align::Center)),
                |ui| {
                    let opacity = ui.opacity();
                    ui.add_enabled_ui(can_seek, |ui| {
                        // Not dimmed for the moment the link is asked for.
                        if resolving {
                            ui.set_opacity(opacity);
                        }
                        seek_bar::show(
                            ui,
                            &mut progress,
                            seek_bar::Progress {
                                duration: f64::from(duration.max(1)),
                                width: control_rect.width(),
                                label: t("Позиция воспроизведения", "Playback position"),
                                loading,
                                dimmed: !can_seek && !resolving,
                            },
                        )
                    })
                    .inner
                },
            )
            .inner;
        if duration > 0 {
            position = progress;
        }
        if let Some(target) = seek_commit(
            &mut self.seek_position,
            position,
            f64::from(duration.max(1)),
            &response,
        ) {
            position = target;
            crate::diagnostics::event(
                "playback",
                &format!(
                    "seek to {:.0}% of the track",
                    target / f64::from(duration.max(1)) * 100.0
                ),
            );
            self.cancel_mix_start();
            self.mix_advance = false;
            self.playlist_controls.cancel_play();
            self.advance_on_load = false;
            self.finished_handled = false;
            self.commit_playback_seek(target);
        }
        release_pointer_focus(&response);
        position
    }
}
