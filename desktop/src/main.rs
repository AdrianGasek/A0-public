#![forbid(unsafe_code)]
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use eframe::egui;
use std::collections::BTreeMap;

mod logic {
    include!(concat!(env!("OUT_DIR"), "/logic.rs"));
}
mod sum;

mod bindings;
pub use bindings::*;

struct Event {
    order: usize,
    id: &'static str,
    activation: Activation,
}

impl Event {
    fn key(event: &egui::Event) -> Option<egui::Key> {
        match event {
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if modifiers.is_none() => Some(*key),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum Activation {
    Button,
    Item(i64),
    Submit { numeric: bool, oversized: bool },
}

impl Activation {
    fn payload(self, input: Option<&String>) -> Result<Payload, &'static str> {
        match self {
            Self::Button => Ok(Payload::Unit),
            Self::Item(index) => Ok(Payload::Number(index)),
            Self::Submit {
                oversized: true, ..
            } => Err("E_LIMIT"),
            Self::Submit { numeric, .. } => {
                let input = input.ok_or("E_ARG")?;
                if numeric {
                    input
                        .trim()
                        .parse::<i64>()
                        .map(Payload::Number)
                        .map_err(|_| "E_ARG")
                } else {
                    input.snapshot().map(Payload::Text)
                }
            }
        }
    }
}

struct Target {
    response: egui::Response,
    id: &'static str,
    activation: Activation,
    edit_field: bool,
}

impl Target {
    fn event(&self, order: usize) -> Event {
        Event {
            order,
            id: self.id,
            activation: self.activation,
        }
    }
}

struct Press {
    widget: egui::Id,
    origin: egui::Pos2,
    time: f64,
}

#[derive(Default)]
struct FrameEvents {
    targets: Vec<Target>,
    pending: Vec<Event>,
}

impl FrameEvents {
    fn target(&mut self, response: egui::Response, id: &'static str, activation: Activation) {
        if response.enabled() {
            self.targets.push(Target {
                response,
                id,
                activation,
                edit_field: false,
            });
        }
    }

    fn edit_field(&mut self, response: egui::Response, id: &'static str, activation: Activation) {
        self.targets.push(Target {
            response,
            id,
            activation,
            edit_field: true,
        });
    }

    fn collect_input(
        &mut self,
        ui: &egui::Ui,
        events: &[egui::Event],
        press: &mut Option<Press>,
        saved_focus: &mut Option<egui::Id>,
    ) {
        let (time, focused) = ui.input(|input| (input.time, input.focused));
        if !focused {
            *press = None;
            *saved_focus = None;
            return;
        }
        let (max_distance, max_duration) = ui.ctx().options(|options| {
            (
                options.input_options.max_click_dist,
                options.input_options.max_click_duration,
            )
        });
        let hit = |pos| {
            let layer = ui.ctx().layer_id_at(pos);
            self.targets.iter().rev().find(|target| {
                target.response.interact_rect.contains(pos)
                    && Some(target.response.layer_id) == layer
            })
        };
        let mut focus = saved_focus.and_then(|id| {
            self.targets
                .iter()
                .position(|target| target.response.id == id)
        });
        let mut focus_changed = false;
        let mut used_focus_key = false;
        for (order, event) in events.iter().enumerate() {
            match *event {
                egui::Event::Key {
                    key: egui::Key::Tab,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.is_none() || modifiers.shift_only() => {
                    if let Some(last) = self.targets.len().checked_sub(1) {
                        focus = Some(if modifiers.shift_only() {
                            focus.and_then(|index| index.checked_sub(1)).unwrap_or(last)
                        } else {
                            focus
                                .filter(|&index| index < last)
                                .map_or(0, |index| index + 1)
                        });
                        focus_changed = true;
                    }
                }
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                } => {
                    focus = None;
                    focus_changed = true;
                }
                egui::Event::Key {
                    key, pressed: true, ..
                } if matches!(key, egui::Key::Space | egui::Key::Enter) => {
                    used_focus_key = true;
                    if let Some(index) = focus {
                        let target = &self.targets[index];
                        if !target.edit_field || key == egui::Key::Enter {
                            self.pending.push(target.event(order));
                        }
                        if target.edit_field && key == egui::Key::Enter {
                            focus = None;
                            focus_changed = true;
                        }
                    }
                }
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                } => {
                    *press = hit(pos).map(|target| Press {
                        widget: target.response.id,
                        origin: pos,
                        time,
                    });
                }
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    ..
                } => {
                    if let Some(start) = press.take()
                        && time - start.time <= max_duration
                        && start.origin.distance(pos) <= max_distance
                        && let Some(target) = hit(pos)
                        && start.widget == target.response.id
                    {
                        if !target.edit_field {
                            self.pending.push(target.event(order));
                        }
                        focus = self
                            .targets
                            .iter()
                            .position(|item| item.response.id == start.widget);
                        focus_changed = true;
                    }
                }
                egui::Event::PointerMoved(pos)
                    if press
                        .as_ref()
                        .is_some_and(|start| start.origin.distance(pos) > max_distance) =>
                {
                    *press = None;
                }
                egui::Event::PointerGone | egui::Event::WindowFocused(false) => *press = None,
                _ => {}
            }
        }
        if focus_changed {
            ui.memory_mut(|memory| {
                if let Some(index) = focus {
                    let id = self.targets[index].response.id;
                    if memory.focused() != Some(id) {
                        memory.request_focus(id);
                    }
                } else if let Some(id) = memory.focused() {
                    memory.surrender_focus(id);
                }
            });
        }
        *saved_focus = ui.memory(|memory| memory.focused());
        // Keep egui activations without a corresponding raw pointer or focus key.
        for target in &self.targets {
            let response = &target.response;
            if !target.edit_field
                && !used_focus_key
                && response.clicked()
                && !response.clicked_by(egui::PointerButton::Primary)
            {
                self.pending.push(target.event(usize::MAX));
            }
        }
    }
}

struct App {
    state: logic::State,
    display: logic::Display,
    magnitude: Option<u128>,
    error: Option<&'static str>,
    input: BTreeMap<&'static str, String>,
    press: Option<Press>,
    focus: Option<egui::Id>,
    #[cfg(test)]
    hits: BTreeMap<&'static str, egui::Rect>,
}

impl App {
    fn new() -> Result<Self, &'static str> {
        let state = (logic::INIT)()?;
        let display = Self::view(&state)?;
        Ok(Self {
            state,
            display,
            magnitude: None,
            error: None,
            input: BTreeMap::new(),
            press: None,
            focus: None,
            #[cfg(test)]
            hits: BTreeMap::new(),
        })
    }

    fn view(state: &logic::State) -> Result<logic::Display, &'static str> {
        logic::project(state)
    }

    fn dispatch(&mut self, id: &str, payload: Result<Payload, &'static str>) {
        self.error = payload
            .and_then(|payload| {
                logic::event(
                    &mut self.state,
                    &mut self.display,
                    &mut self.magnitude,
                    sum::replacement,
                    id,
                    payload,
                )
            })
            .err();
    }

    fn number(&self, field: &str) -> i64 {
        match logic::field(&self.display, field) {
            Some(Field::Number(value)) => value,
            _ => unreachable!("checked integer display binding"),
        }
    }

    fn enabled(&self, field: Option<&str>) -> bool {
        field.is_none_or(|field| {
            matches!(logic::field(&self.display, field), Some(Field::Flag(true)))
        })
    }

    fn label(&self, ui: &mut egui::Ui, label: &str, value: Option<&str>) {
        let Some(value) = value else {
            ui.label(label);
            return;
        };
        let value = match logic::field(&self.display, value).expect("checked display binding") {
            Field::Number(value) => value.to_string(),
            Field::Flag(value) => value.to_string(),
            Field::Text(value) => value.chars().take(256).collect(),
        };
        ui.label(format!("{label}  {value}"));
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let events = ui.input(|input| input.events.clone());
        let mut frame = FrameEvents::default();
        for row in logic::ROWS {
            ui.horizontal_wrapped(|ui| {
                for control in *row {
                    ui.push_id(control.id(), |ui| {
                        self.control(ui, control, &events, &mut frame)
                    });
                }
            });
        }
        frame.collect_input(ui, &events, &mut self.press, &mut self.focus);
        frame.pending.sort_by_key(|event| event.order);
        for event in frame.pending {
            self.dispatch(event.id, event.activation.payload(self.input.get(event.id)));
            if self.error.is_none()
                && let Some(input) = self.input.get_mut(event.id)
            {
                input.clear();
            }
            ui.ctx().request_repaint();
        }
        if let Some(error) = self.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
    }

    fn control(
        &mut self,
        ui: &mut egui::Ui,
        control: &Control,
        events: &[egui::Event],
        frame: &mut FrameEvents,
    ) {
        match *control {
            Control::Label { label, value, .. } => self.label(ui, label, value),
            Control::Meter {
                label, used, left, ..
            } => {
                let used = self.number(used);
                let total = meter_total(used, self.number(left)).expect("checked meter values");
                ui.add(egui::ProgressBar::new(used as f32 / total.max(1) as f32).text(label));
            }
            Control::Button {
                id,
                label,
                enabled,
                shortcut,
            } => {
                let active = self.enabled(enabled);
                let response = ui.add_enabled(active, egui::Button::new(label));
                #[cfg(test)]
                self.hits.insert(id, response.rect);
                frame.target(response, id, Activation::Button);
                let shortcut = match shortcut {
                    Some("left") => Some(egui::Key::ArrowLeft),
                    Some("right") => Some(egui::Key::ArrowRight),
                    Some("r") => Some(egui::Key::R),
                    _ => None,
                };
                if active && let Some(key) = shortcut {
                    for (order, event) in events.iter().enumerate() {
                        if Event::key(event) == Some(key) {
                            frame.pending.push(Event {
                                order,
                                id,
                                activation: Activation::Button,
                            });
                        }
                    }
                }
            }
            Control::Input { id, label, numeric } => {
                let input = self.input.entry(id).or_default();
                let before = input.clone();
                let response = ui.add(
                    egui::TextEdit::singleline(input)
                        .hint_text(label)
                        .char_limit(256),
                );
                let oversized = input.len() > 256;
                if oversized {
                    *input = before;
                    self.error = Some("E_LIMIT");
                }
                let button = ui.button("Apply");
                #[cfg(test)]
                self.hits.insert(id, button.rect);
                let activation = Activation::Submit { numeric, oversized };
                frame.edit_field(response, id, activation);
                frame.target(button, id, activation);
            }
            Control::List {
                id,
                label,
                items,
                selected,
                rows,
            } => {
                let data = logic::items(&self.state, items);
                let selected = self.number(selected);
                ui.vertical(|ui| {
                    ui.label(label);
                    let height = ui.spacing().interact_size.y;
                    egui::ScrollArea::vertical()
                        .max_height(height * rows as f32)
                        .show_rows(ui, height, data.len(), |ui, range| {
                            for index in range.take(rows) {
                                let response = ui.selectable_label(
                                    index as i64 == selected,
                                    data[index].to_string(),
                                );
                                frame.target(response, id, Activation::Item(index as i64));
                            }
                        });
                });
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| self.draw(ui));
    }
}

fn main() -> eframe::Result {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([570., 419.])
            .with_min_inner_size([550., 412.]),
        ..Default::default()
    };
    eframe::run_native(
        "A0",
        opts,
        Box::new(|_| Ok(Box::new(App::new().map_err(std::io::Error::other)?))),
    )
}

#[cfg(all(test, any(test_meter, test_editor)))]
fn draw_test_frame(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) {
    let input = egui::RawInput {
        events,
        ..Default::default()
    };
    let _ = ctx.run_ui(input, |ui| app.draw(ui));
}

#[cfg(all(test, any(test_meter, test_editor)))]
fn test_click(app: &mut App, ctx: &egui::Context, id: &str) {
    let pos = app.hits[id].center();
    for pressed in [true, false] {
        draw_test_frame(
            app,
            ctx,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ],
        );
    }
}

#[cfg(all(test, test_editor))]
mod editor_tests {
    use super::*;

    #[test]
    fn shared_renderer_submits_focused_editor_input_with_enter() {
        let ctx = egui::Context::default();
        let mut app = App::new().unwrap();
        let allocation = app.state.f_data.as_ptr();
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        draw_test_frame(&mut app, &ctx, vec![]);
        for _ in 0..3 {
            draw_test_frame(&mut app, &ctx, vec![key(egui::Key::Tab)]);
        }
        draw_test_frame(&mut app, &ctx, vec![egui::Event::Text("77".into())]);
        draw_test_frame(&mut app, &ctx, vec![key(egui::Key::Enter)]);
        assert_eq!(app.state.f_data, [12, 77]);
        assert_eq!(app.display.f_sum, 89);
        assert_eq!(app.state.f_data.as_ptr(), allocation);
    }

    impl App {
        fn act(&mut self, action: i64, payload: i64) {
            let (id, payload) = match action {
                0 => ("numbers", Payload::Number(payload)),
                1 => ("value", Payload::Number(payload)),
                2 => ("undo", Payload::Unit),
                _ => unreachable!("fixture action"),
            };
            self.dispatch(id, Ok(payload));
        }
    }

    #[test]
    fn shared_renderer_submits_mouse_edits_and_undo_without_copying_data() {
        let ctx = egui::Context::default();
        let mut app = App::new().unwrap();
        let allocation = app.state.f_data.as_ptr();
        draw_test_frame(&mut app, &ctx, vec![]);
        app.input.insert("value", "77".into());
        test_click(&mut app, &ctx, "value");
        assert_eq!(app.state.f_data, [12, 77]);
        assert_eq!(app.display.f_sum, 89);
        assert!(app.display.f_can_undo);
        for _ in 0..2 {
            draw_test_frame(&mut app, &ctx, vec![]);
            assert_eq!(app.display.f_sum, 89);
        }
        app.input.insert("value", "invalid".into());
        test_click(&mut app, &ctx, "value");
        assert_eq!(app.error, Some("E_ARG"));
        assert_eq!(app.state.f_data, [12, 77]);
        test_click(&mut app, &ctx, "undo");
        assert_eq!(app.error, None);
        assert_eq!(app.state.f_data, [12, 34]);
        assert_eq!(app.display.f_sum, 46);
        assert_eq!(app.state.f_data.as_ptr(), allocation);
    }

    #[test]
    fn replacements_match_checked_fold_across_cache_transitions() {
        let mut app = App::new().unwrap();
        let mut data = [12i64, 34, 0];
        app.state.f_data.push(0);
        for (index, value) in [
            (0, i64::MIN),
            (1, i64::MAX),
            (2, 1),
            (1, -1),
            (0, -5),
            (1, 7),
            (2, -3),
        ] {
            app.act(0, index as i64);
            assert_eq!(app.error, None);
            let mut candidate = data;
            candidate[index] = value;
            let sum = candidate.into_iter().try_fold(0i64, i64::checked_add);
            app.act(1, value);
            assert_eq!(app.error, sum.is_none().then_some("E_ARITH"));
            if sum.is_some() {
                data = candidate;
            }
            assert_eq!(app.state.f_data, data);
            assert_eq!(app.display.f_sum, data.into_iter().sum::<i64>());
        }
    }

    #[test]
    fn overflowing_prefix_rejects_an_edit_even_if_the_final_sum_fits() {
        let mut app = App::new().unwrap();
        app.state.f_data.push(-1);
        app.state.f_sum -= 1;
        app.display = App::view(&app.state).unwrap();
        app.act(1, 1);
        app.act(0, 0);
        app.act(1, i64::MAX);
        assert_eq!(app.error, Some("E_ARITH"));
        assert_eq!(app.state.f_data, [12, 1, -1]);
        assert_eq!((app.display.f_selected, app.display.f_sum), (0, 12));
        app.act(2, 0);
        assert_eq!(app.error, None);
        assert_eq!(app.state.f_data, [12, 34, -1]);
        assert_eq!(app.state.f_sum, 45);
    }

    #[test]
    fn editor_events_keep_the_committed_allocation() {
        for n in [2, 1_000_000] {
            let mut app = App::new().unwrap();
            app.state.f_data.resize(n, 0);
            let data = app.state.f_data.as_ptr();
            for (action, payload, error, sum) in [
                (0, 0, None, 46),
                (1, 1, None, 35),
                (1, i64::MAX, Some("E_ARITH"), 35),
                (2, 0, None, 46),
            ] {
                app.act(action, payload);
                assert_eq!(app.error, error);
                assert_eq!(app.state.f_data.as_ptr(), data);
                assert_eq!(app.state.f_data.len(), n);
                assert_eq!(app.state.f_sum, sum);
            }
        }
    }

    #[test]
    fn invalid_events_preserve_the_edit_and_its_undo_target() {
        let mut app = App::new().unwrap();
        assert_eq!(app.state.f_data, [12, 34]);
        assert_eq!(app.state.f_sum, 46);
        app.act(1, 77);
        assert_eq!((app.display.f_selected, app.display.f_sum), (1, 89));
        assert!(app.display.f_can_undo);
        app.act(0, 0);
        for (action, payload, error) in [(0, 2, "E_BOUNDS"), (1, i64::MAX, "E_ARITH")] {
            app.act(action, payload);
            assert_eq!(app.error, Some(error));
            assert_eq!(app.state.f_data, [12, 77]);
            let view = &app.display;
            assert_eq!((view.f_selected, view.f_sum), (0, 89));
            assert!(view.f_can_undo);
        }
        app.act(2, 0);
        assert_eq!(app.error, None);
        assert_eq!(app.state.f_data, [12, 34]);
        let view = &app.display;
        assert_eq!(view.f_sum, 46);
        assert!(!view.f_can_undo);
        app.act(2, 0);
        assert_eq!(app.error, None);
        assert_eq!(app.state.f_data, [12, 34]);
        assert_eq!(app.display.f_selected, 0);
    }

    #[test]
    fn undo_restores_only_the_latest_edit() {
        let mut app = App::new().unwrap();
        app.act(1, 77);
        app.act(0, 0);
        app.act(1, -7);
        assert_eq!(app.state.f_data, [-7, 77]);
        assert_eq!(app.state.f_sum, 70);
        app.act(2, 0);
        assert_eq!(app.state.f_data, [12, 77]);
        assert_eq!(app.state.f_sum, 89);
        assert!(!App::view(&app.state).unwrap().f_can_undo);
    }
}

#[cfg(all(test, test_meter))]
mod tests {
    use super::*;
    use logic::{a0_available, a0_cost};

    #[test]
    fn shared_renderer_uses_focus_at_the_position_of_the_activation() {
        let key = |key, modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let ctx = egui::Context::default();
        let mut app = App::new().unwrap();
        draw_test_frame(&mut app, &ctx, vec![]);
        for _ in 0..2 {
            draw_test_frame(
                &mut app,
                &ctx,
                vec![key(egui::Key::Tab, egui::Modifiers::NONE)],
            );
        }
        let space = || key(egui::Key::Space, egui::Modifiers::NONE);
        let tab = || key(egui::Key::Tab, egui::Modifiers::NONE);
        draw_test_frame(&mut app, &ctx, vec![space()]);
        assert_eq!(app.state, 11);
        draw_test_frame(&mut app, &ctx, vec![space(), tab()]);
        assert_eq!(app.state, 10);
        draw_test_frame(
            &mut app,
            &ctx,
            vec![key(egui::Key::Tab, egui::Modifiers::SHIFT)],
        );
        draw_test_frame(&mut app, &ctx, vec![tab(), space()]);
        assert_eq!(app.state, 11);
    }

    #[test]
    fn shared_renderer_orders_focused_buttons_with_shortcuts() {
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        let ctx = egui::Context::default();
        let mut app = App::new().unwrap();
        draw_test_frame(&mut app, &ctx, vec![]);
        for _ in 0..3 {
            draw_test_frame(&mut app, &ctx, vec![key(egui::Key::Tab)]);
        }
        let baseline = app.state;
        draw_test_frame(&mut app, &ctx, vec![key(egui::Key::Space)]);
        assert_eq!(app.state, baseline + 1);
        draw_test_frame(
            &mut app,
            &ctx,
            vec![key(egui::Key::Space), key(egui::Key::R)],
        );
        assert_eq!(app.state, 0);
        draw_test_frame(
            &mut app,
            &ctx,
            vec![
                key(egui::Key::R),
                key(egui::Key::Space),
                key(egui::Key::Enter),
            ],
        );
        assert_eq!(app.state, 2);
    }

    #[test]
    fn shared_renderer_keeps_two_mouse_activations_of_one_button_in_a_frame() {
        let ctx = egui::Context::default();
        let mut app = App::new().unwrap();
        draw_test_frame(&mut app, &ctx, vec![]);
        test_click(&mut app, &ctx, "reset");
        assert_eq!(app.state, 0);

        let pos = app.hits["add"].center();
        let mut events = vec![egui::Event::PointerMoved(pos)];
        events.extend(
            [true, false, true, false].map(|pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            }),
        );
        draw_test_frame(&mut app, &ctx, events);
        assert_eq!(app.state, 2);
        assert_eq!(app.display.f_used, 128);
    }

    #[test]
    fn shared_renderer_orders_mouse_and_keyboard_and_cancels_dragged_presses() {
        let ctx = egui::Context::default();
        let mut app = App::new().unwrap();
        draw_test_frame(&mut app, &ctx, vec![]);
        let pos = app.hits["add"].center();
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let reset = egui::Event::Key {
            key: egui::Key::R,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        draw_test_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(pos),
                button(true),
                button(false),
                reset,
                button(true),
                button(false),
            ],
        );
        assert_eq!(app.state, 1);
        draw_test_frame(&mut app, &ctx, vec![button(true)]);
        draw_test_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(pos + egui::vec2(20.0, 0.0)),
                egui::Event::PointerMoved(pos),
                button(false),
            ],
        );
        assert_eq!(app.state, 1);
    }

    #[test]
    fn shared_renderer_dispatches_a_mouse_button_by_its_manifest_id() {
        let ctx = egui::Context::default();
        let mut app = App::new().unwrap();
        draw_test_frame(&mut app, &ctx, vec![]);
        test_click(&mut app, &ctx, "reset");
        assert_eq!(app.state, 0);
        test_click(&mut app, &ctx, "add");
        assert_eq!(app.state, 1);
        assert_eq!(app.display.f_used, 64);
    }
    #[test]
    fn window_events_respect_the_budget() {
        let ctx = egui::Context::default();
        let mut state = App::new().unwrap();
        state.state = 31;
        state.display = App::view(&state.state).unwrap();
        for _ in 0..2 {
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| state.draw(ui));
            assert_eq!((state.state, state.error), (31, None));
        }
        use egui::Key::{ArrowLeft, ArrowRight, R};
        for (keys, n, used) in [
            (&[ArrowRight][..], 32, 2048),
            (&[ArrowRight], 32, 2048),
            (&[ArrowLeft], 31, 1984),
            (&[R], 0, 0),
            (&[ArrowLeft], 0, 0),
            (&[ArrowRight], 1, 64),
            (&[R, ArrowRight, ArrowRight], 2, 128),
            (&[], 2, 128),
            (&[R], 0, 0),
        ] {
            let events = keys.iter().flat_map(|&key| {
                [true, false].map(|pressed| egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Default::default(),
                })
            });
            let input = egui::RawInput {
                events: events.collect(),
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| state.draw(ui));
            assert_eq!((state.state, state.error), (n, None));
            assert_eq!(a0_cost(n), Ok(used));
            assert_eq!(a0_available(n), Ok(2048 - used));
        }
        assert!(matches!(App::view(&33), Err("E_RANGE")));
    }
}
