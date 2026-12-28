//! Player shortcuts. Focused widgets keep their own keyboard behavior; callers
//! also suppress this reader while an application modal or menu is open.
use eframe::egui::{self, Event, Key, Modifiers};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    TogglePause,
    Seek(f64),
    Volume(f32),
    Previous,
    Next,
    /// Ctrl+R or F5: refresh the open page, like its Refresh button.
    Reload,
    /// Ctrl+F: type in the open list's search field.
    Find,
    /// Page Down (1) or Page Up (-1): scroll the list under the pointer by
    /// about a screen.
    Page(f32),
    /// Home: back to the top of the list under the pointer.
    Top,
    /// End: to the bottom of the list under the pointer.
    Bottom,
}

struct Binding {
    command: Command,
    repeat: bool,
}

/// W, A, S and D, by their place on the keyboard (so they work in any
/// layout, Russian included), act like the arrows they stand in for.
fn arrow(key: Key, physical: Option<Key>) -> Key {
    match physical.unwrap_or(key) {
        Key::W => Key::ArrowUp,
        Key::A => Key::ArrowLeft,
        Key::S => Key::ArrowDown,
        Key::D => Key::ArrowRight,
        _ => key,
    }
}

fn binding(key: Key, modifiers: Modifiers) -> Option<Binding> {
    if modifiers.alt || modifiers.shift || (modifiers.ctrl && modifiers.mac_cmd) {
        return None;
    }
    if modifiers.ctrl || modifiers.mac_cmd || modifiers.command {
        let command = match key {
            Key::ArrowLeft => Command::Previous,
            Key::ArrowRight => Command::Next,
            Key::R => Command::Reload,
            Key::F => Command::Find,
            _ => return None,
        };
        return Some(Binding {
            command,
            repeat: false,
        });
    }
    let command = match key {
        Key::Space => Command::TogglePause,
        Key::ArrowLeft => Command::Seek(-5.0),
        Key::ArrowRight => Command::Seek(5.0),
        Key::ArrowUp => Command::Volume(0.05),
        Key::ArrowDown => Command::Volume(-0.05),
        // F5 refreshes the open page, like Ctrl+R.
        Key::F5 => Command::Reload,
        Key::PageDown => Command::Page(1.0),
        Key::PageUp => Command::Page(-1.0),
        Key::Home => Command::Top,
        Key::End => Command::Bottom,
        _ => return None,
    };
    Some(Binding {
        command,
        // A held Page key glides on instead of repeating page jumps.
        repeat: !matches!(
            key,
            Key::Space | Key::F5 | Key::Home | Key::End | Key::PageDown | Key::PageUp
        ),
    })
}

fn last_read_id(context: &egui::Context) -> egui::Id {
    egui::Id::new("player-shortcuts-last-frame").with(context.viewport_id())
}

fn quit_focus_id(context: &egui::Context) -> egui::Id {
    egui::Id::new("quit-shortcut-focused-at").with(context.viewport_id())
}

fn space_id(context: &egui::Context) -> egui::Id {
    egui::Id::new("player-space-presses").with(context.viewport_id())
}

/// Takes Space out of this frame's input before any widget is drawn, so it
/// only ever pauses or resumes. egui treats Space as a click on whatever holds
/// focus, and a click focuses buttons, switches and rows: Space pressed after
/// clicking one clicked it again instead of pausing. A focused text field
/// keeps Space for typing. The presses are kept for [`read`] in this frame.
pub fn take_space(context: &egui::Context) {
    if context.current_pass_index() != 0
        || context.text_edit_focused()
        || !context.input(|input| input.focused)
    {
        return;
    }
    let mut presses = 0_usize;
    context.input_mut(|input| {
        input.events.retain(|event| {
            let Event::Key {
                key: Key::Space,
                modifiers,
                pressed,
                repeat,
                ..
            } = event
            else {
                return true;
            };
            // Releases stay: egui only clicks on a press.
            if !*pressed {
                return true;
            }
            if !*repeat && binding(Key::Space, *modifiers).is_some() {
                presses += 1;
            }
            false
        });
    });
    if presses > 0 {
        let frame = context.cumulative_frame_nr();
        let id = space_id(context);
        context.data_mut(|data| data.insert_temp(id, (frame, presses)));
    }
}

/// Ctrl+Q held to close another application goes on repeating in the window
/// that takes the focus next, and egui sees its first repeat as a new press.
/// It comes this soon after the focus, in seconds.
const QUIT_FOCUS_GRACE: f64 = 0.6;

/// Whether Ctrl+Q (Cmd+Q) was pressed, taking it out of this frame's input.
/// It quits from anywhere: over a text field, a dialog or an open menu too.
/// A key held since another window does not count.
pub fn take_quit(context: &egui::Context) -> bool {
    if context.current_pass_index() != 0 {
        return false;
    }
    let id = quit_focus_id(context);
    let (now, focused, gained) = context.input(|input| {
        let gained = input
            .events
            .iter()
            .any(|event| matches!(event, Event::WindowFocused(true)));
        (input.time, input.focused, gained)
    });
    if gained {
        context.data_mut(|data| data.insert_temp(id, now));
    }
    if !focused {
        return false;
    }
    let settled = context
        .data(|data| data.get_temp::<f64>(id))
        .is_none_or(|at| now - at >= QUIT_FOCUS_GRACE);
    let mut quit = false;
    context.input_mut(|input| {
        input.events.retain(|event| {
            let Event::Key {
                key: Key::Q,
                modifiers,
                pressed: true,
                repeat,
                ..
            } = event
            else {
                return true;
            };
            if !modifiers.command || modifiers.alt || modifiers.shift {
                return true;
            }
            quit |= !repeat && settled;
            false
        });
    });
    quit
}

/// Forgets the keys of a closed window. Its memory is copied to the window
/// that replaces it, whose frames count from zero again: a Space kept for its
/// frame's number would be pressed once more on reaching that number.
pub fn forget(context: &egui::Context) {
    let space = space_id(context);
    let (last, focused) = (last_read_id(context), quit_focus_id(context));
    context.data_mut(|data| {
        data.remove::<(u64, usize)>(space);
        data.remove::<u64>(last);
        data.remove::<f64>(focused);
    });
}

/// How many Space presses [`take_space`] took out of this frame's input.
pub fn space_presses(context: &egui::Context) -> usize {
    let frame = context.cumulative_frame_nr();
    let id = space_id(context);
    context
        .data(|data| data.get_temp::<(u64, usize)>(id))
        .filter(|(taken, _)| *taken == frame)
        .map_or(0, |(_, presses)| presses)
}

/// Consume player shortcuts once per frame, in their original event order
/// (Space taken earlier by [`take_space`] comes first).
///
/// Pointer-origin focus on track rows and transport buttons should be released
/// by their caller, so playback keys work after clicking them. Keyboard focus
/// remains protected for every other key: sliders, switches and text fields
/// must not receive both their own action and a global player action from the
/// same key. Space belongs to the player unless a text field is focused.
pub fn read(context: &egui::Context) -> Vec<Command> {
    if context.current_pass_index() != 0
        || context.text_edit_focused()
        || !context.input(|input| input.focused)
    {
        return Vec::new();
    }
    let frame = context.cumulative_frame_nr();
    let id = last_read_id(context);
    let already_read = context.data_mut(|data| {
        if data.get_temp::<u64>(id) == Some(frame) {
            true
        } else {
            data.insert_temp(id, frame);
            false
        }
    });
    if already_read {
        return Vec::new();
    }
    let mut commands = vec![Command::TogglePause; space_presses(context)];
    if context.egui_wants_keyboard_input() {
        return commands;
    }
    context.input_mut(|input| {
        input.events.retain(|event| {
            let Event::Key {
                key,
                physical_key,
                modifiers,
                pressed: true,
                repeat,
                ..
            } = event
            else {
                return true;
            };
            let Some(binding) = binding(arrow(*key, *physical_key), *modifiers) else {
                return true;
            };
            if !repeat || binding.repeat {
                commands.push(binding.command);
            }
            false
        });
    });
    commands
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: Key, modifiers: Modifiers, pressed: bool, repeat: bool) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat,
            modifiers,
        }
    }

    fn frame(
        context: &egui::Context,
        events: Vec<Event>,
        focused: bool,
        mut widgets: impl FnMut(&mut egui::Ui),
    ) -> (Vec<Command>, Vec<Event>) {
        let mut commands = Vec::new();
        let mut remaining = Vec::new();
        let mut output = context.run_ui(
            egui::RawInput {
                focused,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 160.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                take_space(context);
                widgets(ui);
                if context.current_pass_index() == 0 {
                    commands = read(context);
                    assert!(
                        read(context).is_empty(),
                        "Shortcuts fired twice in one frame"
                    );
                    remaining = context.input(|input| input.events.clone());
                }
            },
        );
        output.textures_delta.clear();
        (commands, remaining)
    }

    #[test]
    fn plain_playback_keys_map_to_exact_steps_and_are_consumed_once() {
        let context = egui::Context::default();
        let events = [
            Key::Space,
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::ArrowUp,
            Key::ArrowDown,
        ]
        .into_iter()
        .map(|key_name| key(key_name, Modifiers::NONE, true, false))
        .collect();
        let (commands, remaining) = frame(&context, events, true, |_| {});
        assert_eq!(
            commands,
            [
                Command::TogglePause,
                Command::Seek(-5.0),
                Command::Seek(5.0),
                Command::Volume(0.05),
                Command::Volume(-0.05),
            ]
        );
        assert!(remaining.is_empty());
    }

    #[test]
    fn wasd_by_its_place_on_the_keyboard_acts_like_the_arrows() {
        // Another layout: the key under W types a comma, but still turns it up.
        let physical = |logical, place| Event::Key {
            key: logical,
            physical_key: Some(place),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let context = egui::Context::default();
        let events = vec![
            key(Key::A, Modifiers::NONE, true, false),
            key(Key::D, Modifiers::NONE, true, false),
            physical(Key::Comma, Key::W),
            key(Key::S, Modifiers::NONE, true, false),
            key(Key::D, Modifiers::NONE, true, true),
        ];
        let (commands, remaining) = frame(&context, events, true, |_| {});
        assert_eq!(
            commands,
            [
                Command::Seek(-5.0),
                Command::Seek(5.0),
                Command::Volume(0.05),
                Command::Volume(-0.05),
                Command::Seek(5.0),
            ]
        );
        assert!(remaining.is_empty());

        let context = egui::Context::default();
        let events = vec![
            key(Key::A, Modifiers::CTRL, true, false),
            key(Key::D, Modifiers::COMMAND, true, false),
            key(Key::W, Modifiers::CTRL, true, false),
        ];
        let (commands, remaining) = frame(&context, events, true, |_| {});
        assert_eq!(commands, [Command::Previous, Command::Next]);
        assert_eq!(remaining.len(), 1, "Ctrl+W has no player action");

        // A key typing W elsewhere on the keyboard is not the W place.
        let context = egui::Context::default();
        let events = vec![physical(Key::W, Key::Comma)];
        let (commands, remaining) = frame(&context, events.clone(), true, |_| {});
        assert!(commands.is_empty());
        assert_eq!(remaining, events);

        let context = egui::Context::default();
        let mut text = String::new();
        frame(&context, vec![], true, |ui| {
            ui.add(egui::TextEdit::singleline(&mut text).id_salt("query"))
                .request_focus();
        });
        let events = vec![
            key(Key::W, Modifiers::NONE, true, false),
            Event::Text("w".into()),
        ];
        let (commands, _) = frame(&context, events, true, |ui| {
            ui.add(egui::TextEdit::singleline(&mut text).id_salt("query"));
        });
        assert!(commands.is_empty());
        assert_eq!(text, "w", "Typing W must stay in the search field");
    }

    #[test]
    fn page_keys_scroll_and_home_goes_to_the_top_but_not_while_typing() {
        let context = egui::Context::default();
        let events = [Key::PageDown, Key::PageUp, Key::Home, Key::End]
            .into_iter()
            .map(|key_name| key(key_name, Modifiers::NONE, true, false))
            .collect();
        let (commands, remaining) = frame(&context, events, true, |_| {});
        assert_eq!(
            commands,
            [
                Command::Page(1.0),
                Command::Page(-1.0),
                Command::Top,
                Command::Bottom,
            ]
        );
        assert!(remaining.is_empty());
        // Held keys do not repeat: a held Page key glides on instead.
        let (commands, remaining) = frame(
            &context,
            vec![
                key(Key::PageDown, Modifiers::NONE, true, true),
                key(Key::Home, Modifiers::NONE, true, true),
                key(Key::End, Modifiers::NONE, true, true),
            ],
            true,
            |_| {},
        );
        assert!(commands.is_empty() && remaining.is_empty());
        // A focused text field keeps Home and End for its cursor.
        let mut text = String::from("search");
        let context = egui::Context::default();
        let mut field = |ui: &mut egui::Ui| {
            let response = ui.text_edit_singleline(&mut text);
            response.request_focus();
        };
        frame(&context, Vec::new(), true, &mut field);
        let (commands, _) = frame(
            &context,
            vec![
                key(Key::Home, Modifiers::NONE, true, false),
                key(Key::End, Modifiers::NONE, true, false),
            ],
            true,
            &mut field,
        );
        assert!(commands.is_empty());
    }

    #[test]
    fn control_or_platform_command_changes_tracks_but_extra_modifiers_do_not() {
        for modifiers in [
            Modifiers::CTRL,
            Modifiers::CTRL | Modifiers::COMMAND,
            Modifiers::MAC_CMD | Modifiers::COMMAND,
            Modifiers::COMMAND,
        ] {
            let context = egui::Context::default();
            let (commands, _) = frame(
                &context,
                vec![
                    key(Key::ArrowLeft, modifiers, true, false),
                    key(Key::ArrowRight, modifiers, true, false),
                ],
                true,
                |_| {},
            );
            assert_eq!(commands, [Command::Previous, Command::Next]);
        }
        for (key_name, modifiers) in [
            (Key::ArrowLeft, Modifiers::ALT),
            (Key::ArrowRight, Modifiers::SHIFT),
            (Key::ArrowRight, Modifiers::CTRL | Modifiers::SHIFT),
            (Key::ArrowRight, Modifiers::CTRL | Modifiers::ALT),
            (Key::ArrowLeft, Modifiers::CTRL | Modifiers::MAC_CMD),
            (Key::ArrowUp, Modifiers::CTRL),
            (Key::ArrowDown, Modifiers::COMMAND),
            (Key::W, Modifiers::CTRL),
            (Key::Q, Modifiers::NONE),
        ] {
            let context = egui::Context::default();
            let events = vec![key(key_name, modifiers, true, false)];
            let (commands, remaining) = frame(&context, events.clone(), true, |_| {});
            assert!(commands.is_empty());
            assert_eq!(remaining, events);
        }
        // Space with a modifier does nothing, not even click a focused control.
        let context = egui::Context::default();
        let events = vec![key(Key::Space, Modifiers::COMMAND, true, false)];
        let (commands, remaining) = frame(&context, events, true, |_| {});
        assert!(commands.is_empty() && remaining.is_empty());
    }

    #[test]
    fn ctrl_q_quits_over_a_text_field_but_not_held_or_with_other_modifiers() {
        // Frames of (time, events), the window focused or not: which quit.
        let quits = |focused: bool, frames: Vec<(f64, Vec<Event>)>| -> Vec<bool> {
            let context = egui::Context::default();
            let mut text = String::new();
            let quits = frames
                .into_iter()
                .map(|(time, events)| {
                    let mut quit = false;
                    let mut output = context.run_ui(
                        egui::RawInput {
                            focused,
                            time: Some(time),
                            events,
                            ..Default::default()
                        },
                        |ui| {
                            quit |= take_quit(ui.ctx());
                            ui.text_edit_singleline(&mut text).request_focus();
                        },
                    );
                    output.textures_delta.clear();
                    quit
                })
                .collect();
            assert!(text.is_empty());
            quits
        };
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        let press = |modifiers| key(Key::Q, modifiers, true, false);
        let after_a_frame =
            |focused, event| quits(focused, vec![(0.0, vec![]), (0.1, vec![event])]);
        assert_eq!(after_a_frame(true, press(ctrl)), [false, true]);
        assert_eq!(after_a_frame(false, press(ctrl)), [false, false]);
        for modifiers in [
            Modifiers::NONE,
            ctrl | Modifiers::SHIFT,
            ctrl | Modifiers::ALT,
        ] {
            assert_eq!(after_a_frame(true, press(modifiers)), [false, false]);
        }
        // Held since closing another application, then pressed anew.
        let focus = Event::WindowFocused(true);
        assert_eq!(
            quits(
                true,
                vec![
                    (5.0, vec![focus]),
                    (5.3, vec![press(ctrl)]),
                    (5.7, vec![press(ctrl)]),
                    (6.5, vec![press(ctrl)]),
                    (6.6, vec![key(Key::Q, ctrl, false, false)]),
                    (6.8, vec![press(ctrl)]),
                ],
            ),
            [false, false, false, false, false, true]
        );
    }

    #[test]
    fn only_seek_and_volume_repeat_while_holding_a_key() {
        for (key_name, modifiers, initial, repeated) in [
            (Key::Space, Modifiers::NONE, Command::TogglePause, None),
            (Key::ArrowRight, Modifiers::CTRL, Command::Next, None),
            (Key::ArrowLeft, Modifiers::CTRL, Command::Previous, None),
            (Key::R, Modifiers::CTRL, Command::Reload, None),
            (Key::F5, Modifiers::NONE, Command::Reload, None),
            (
                Key::ArrowRight,
                Modifiers::NONE,
                Command::Seek(5.0),
                Some(Command::Seek(5.0)),
            ),
            (
                Key::ArrowUp,
                Modifiers::NONE,
                Command::Volume(0.05),
                Some(Command::Volume(0.05)),
            ),
        ] {
            let context = egui::Context::default();
            let (commands, _) = frame(
                &context,
                vec![key(key_name, modifiers, true, false)],
                true,
                |_| {},
            );
            assert_eq!(commands, [initial]);
            let (commands, remaining) = frame(
                &context,
                vec![key(key_name, modifiers, true, true)],
                true,
                |_| {},
            );
            assert_eq!(commands, repeated.into_iter().collect::<Vec<_>>());
            assert!(remaining.is_empty());
            let (commands, remaining) = frame(
                &context,
                vec![key(key_name, modifiers, false, false)],
                true,
                |_| {},
            );
            assert!(commands.is_empty());
            assert_eq!(
                remaining.len(),
                1,
                "Key releases must stay available to egui"
            );
        }
    }

    #[test]
    fn focused_text_edit_keeps_typing_caret_shortcuts_and_space() {
        let context = egui::Context::default();
        let mut text = String::from("alpha beta");
        frame(&context, vec![], true, |ui| {
            ui.add(egui::TextEdit::singleline(&mut text).id_salt("query"))
                .request_focus();
        });
        let events = vec![
            key(Key::Space, Modifiers::NONE, true, false),
            Event::Text(" ".into()),
            key(Key::ArrowLeft, Modifiers::CTRL, true, false),
        ];
        let mut before = Vec::new();
        let (commands, remaining) = frame(&context, events, true, |ui| {
            ui.add(egui::TextEdit::singleline(&mut text).id_salt("query"));
            assert!(context.text_edit_focused());
            before = context.input(|input| input.events.clone());
        });
        assert!(commands.is_empty());
        assert_eq!(remaining, before, "A focused edit's events were stolen");
    }

    #[test]
    fn focused_slider_owns_its_arrows() {
        let context = egui::Context::default();
        let mut value = 0.5_f32;
        frame(&context, vec![], true, |ui| {
            ui.add(egui::Slider::new(&mut value, 0.0..=1.0))
                .request_focus();
        });
        let (commands, _) = frame(
            &context,
            vec![key(Key::ArrowRight, Modifiers::NONE, true, false)],
            true,
            |ui| {
                ui.add(egui::Slider::new(&mut value, 0.0..=1.0));
            },
        );
        assert!(commands.is_empty());
        assert!(value > 0.5, "The focused slider should receive its own key");
    }

    #[test]
    fn space_pauses_instead_of_clicking_a_focused_control() {
        let context = egui::Context::default();
        frame(&context, vec![], true, |ui| {
            ui.button("A control").request_focus();
        });
        let mut clicked = false;
        let (commands, remaining) = frame(
            &context,
            vec![
                key(Key::Space, Modifiers::NONE, true, false),
                key(Key::ArrowRight, Modifiers::NONE, true, false),
            ],
            true,
            |ui| {
                clicked |= ui.button("A control").clicked();
            },
        );
        assert!(!clicked, "Space clicked the focused button");
        assert_eq!(commands, [Command::TogglePause]);
        assert_eq!(
            remaining,
            [key(Key::ArrowRight, Modifiers::NONE, true, false)],
            "Other keys stay with the focused control"
        );

        // A held Space neither clicks it again nor pauses again.
        let (commands, _) = frame(
            &context,
            vec![key(Key::Space, Modifiers::NONE, true, true)],
            true,
            |ui| {
                clicked |= ui.button("A control").clicked();
            },
        );
        assert!(!clicked && commands.is_empty());
    }

    #[test]
    fn an_unfocused_window_does_not_act_on_or_consume_playback_keys() {
        let context = egui::Context::default();
        let events = vec![key(Key::Space, Modifiers::NONE, true, false)];
        let (commands, remaining) = frame(&context, events.clone(), false, |_| {});
        assert!(commands.is_empty());
        assert_eq!(remaining, events);
    }
}
