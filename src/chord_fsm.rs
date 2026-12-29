//! Pure, platform-independent chord state machine. All Win32 interaction lives
//! in `input_hook`; this module is exercised headlessly with synthetic events.

use crate::wheel_math::{DEFAULT_DEADZONE_DIP, select_index};

pub const BIT_X1: u8 = 1;
pub const BIT_X2: u8 = 2;
pub const BIT_L: u8 = 4;
pub const BIT_R: u8 = 8;
pub const BIT_M: u8 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Idle,
    PendingFirst { button: u16 },
    PassthroughHeld { button: u16 },
    WheelOpen,
    AwaitOtherUp,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectionLayout {
    pub top_left_x: f32,
    pub top_left_y: f32,
    pub size_px: f32,
    pub scale: f32,
    pub count: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Effects {
    /// Call CallNextHookEx instead of swallowing the event.
    pub pass: bool,
    pub kill_chord_timer: bool,
    pub arm_chord_timer_ms: u32,
    /// Replay a side-button click: (button, include_up).
    pub replay_click: Option<(u16, bool)>,
    pub open_wheel: bool,
    /// Some(Some(index)) selects an item; Some(None) clears selection.
    pub select: Option<Option<usize>>,
    /// Some(Some(index)) commits an item; Some(None) cancels.
    pub finish: Option<Option<usize>>,
}

pub struct ChordFsm {
    mode: Mode,
    held_mask: u8,
    selection: Option<usize>,
    last_point: (f32, f32),
    chord_window_ms: u32,
}

impl ChordFsm {
    pub fn new(chord_window_ms: u32) -> Self {
        Self {
            mode: Mode::Idle,
            held_mask: 0,
            selection: None,
            last_point: (0.0, 0.0),
            chord_window_ms,
        }
    }

    pub fn set_chord_window_ms(&mut self, ms: u32) {
        self.chord_window_ms = ms;
    }

    #[cfg(test)]
    pub fn mode(&self) -> Mode {
        self.mode
    }

    #[cfg(test)]
    pub fn held_mask(&self) -> u8 {
        self.held_mask
    }

    pub fn selection_at(point: (f32, f32), layout: Option<SelectionLayout>) -> Option<usize> {
        let layout = layout?;
        select_index(
            point.0 - layout.top_left_x,
            point.1 - layout.top_left_y,
            layout.size_px,
            layout.scale,
            layout.count,
            DEFAULT_DEADZONE_DIP,
        )
    }

    pub fn on_x_down(&mut self, button: u16, blocked: bool, point: (f32, f32)) -> Effects {
        let mut fx = Effects::default();
        if button != 1 && button != 2 {
            fx.pass = true;
            return fx;
        }
        let bit = x_bit(button);
        match self.mode {
            Mode::Idle => {
                if blocked {
                    fx.pass = true;
                } else {
                    self.mode = Mode::PendingFirst { button };
                    self.last_point = point;
                    fx.arm_chord_timer_ms = self.chord_window_ms;
                }
            }
            Mode::PendingFirst { button: first } => {
                if first == button {
                    fx.pass = true;
                } else if blocked {
                    // `first` is still physically held: replay only its DOWN and
                    // transition to PassthroughHeld so its real UP passes through
                    // instead of being delivered a second time.
                    self.mode = Mode::PassthroughHeld { button: first };
                    fx.kill_chord_timer = true;
                    fx.replay_click = Some((first, false));
                    fx.pass = true;
                } else {
                    self.mode = Mode::WheelOpen;
                    self.selection = None;
                    self.last_point = point;
                    self.held_mask |= x_bit(first) | bit;
                    fx.kill_chord_timer = true;
                    fx.open_wheel = true;
                }
            }
            Mode::WheelOpen => {
                self.held_mask |= bit;
            }
            Mode::AwaitOtherUp => {
                if self.held_mask & bit == 0 {
                    fx.pass = true;
                }
            }
            Mode::PassthroughHeld { .. } => fx.pass = true,
        }
        fx
    }

    pub fn on_x_up(
        &mut self,
        button: u16,
        point: (f32, f32),
        layout: Option<SelectionLayout>,
    ) -> Effects {
        let mut fx = Effects::default();
        if button != 1 && button != 2 {
            fx.pass = true;
            return fx;
        }
        let bit = x_bit(button);
        match self.mode {
            Mode::PendingFirst { button: first } if first == button => {
                self.mode = Mode::Idle;
                fx.kill_chord_timer = true;
                fx.replay_click = Some((button, true));
            }
            Mode::PendingFirst { .. } => fx.pass = true,
            Mode::PassthroughHeld { button: first } if first == button => {
                self.mode = Mode::Idle;
                fx.pass = true;
            }
            Mode::PassthroughHeld { .. } => fx.pass = true,
            Mode::WheelOpen => {
                let selected = Self::selection_at(point, layout);
                self.selection = None;
                self.held_mask &= !bit;
                self.mode = if self.held_mask != 0 {
                    Mode::AwaitOtherUp
                } else {
                    Mode::Idle
                };
                fx.finish = Some(selected);
            }
            Mode::AwaitOtherUp => {
                if self.held_mask & bit != 0 {
                    self.held_mask &= !bit;
                    if self.held_mask == 0 {
                        self.mode = Mode::Idle;
                    }
                } else {
                    fx.pass = true;
                }
            }
            Mode::Idle => fx.pass = true,
        }
        fx
    }

    pub fn on_other_button(&mut self, bit: u8, down: bool) -> Effects {
        let mut fx = Effects::default();
        match self.mode {
            Mode::WheelOpen => {
                if down {
                    self.held_mask |= bit;
                } else if self.held_mask & bit != 0 {
                    self.held_mask &= !bit;
                } else {
                    fx.pass = true;
                }
            }
            Mode::AwaitOtherUp => {
                if down {
                    fx.pass = true;
                } else if self.held_mask & bit != 0 {
                    self.held_mask &= !bit;
                    if self.held_mask == 0 {
                        self.mode = Mode::Idle;
                    }
                } else {
                    fx.pass = true;
                }
            }
            _ => fx.pass = true,
        }
        fx
    }

    pub fn on_move(&mut self, point: (f32, f32), layout: Option<SelectionLayout>) -> Effects {
        self.last_point = point;
        let mut fx = Effects {
            pass: true,
            ..Default::default()
        };
        if self.mode == Mode::WheelOpen
            && let Some(layout) = layout
        {
            let selected = Self::selection_at(point, Some(layout));
            if selected != self.selection {
                self.selection = selected;
                fx.select = Some(selected);
            }
        }
        fx
    }

    /// Called on the hook thread's chord-window timer.
    pub fn on_chord_timeout(&mut self) -> Effects {
        let mut fx = Effects {
            kill_chord_timer: true,
            ..Default::default()
        };
        if let Mode::PendingFirst { button } = self.mode {
            self.mode = Mode::PassthroughHeld { button };
            fx.replay_click = Some((button, false));
        }
        fx
    }

    /// Called when the UI cancels an open wheel (Esc, right-click, foreground
    /// change, blocking rule change, etc.).
    pub fn on_cancel(&mut self) -> Effects {
        let mut fx = Effects::default();
        match self.mode {
            Mode::PendingFirst { button } => {
                self.mode = Mode::PassthroughHeld { button };
                fx.kill_chord_timer = true;
                fx.replay_click = Some((button, false));
            }
            Mode::WheelOpen => {
                self.selection = None;
                self.mode = if self.held_mask != 0 {
                    Mode::AwaitOtherUp
                } else {
                    Mode::Idle
                };
            }
            _ => {}
        }
        fx
    }

    /// Called when the wheel layout is published, so the current cursor can
    /// select immediately (e.g. near a monitor edge where the wheel is clamped).
    pub fn on_wheel_ready(
        &mut self,
        cursor: (f32, f32),
        layout: Option<SelectionLayout>,
    ) -> Effects {
        self.last_point = cursor;
        let mut fx = Effects::default();
        if self.mode == Mode::WheelOpen
            && let Some(layout) = layout
        {
            let selected = Self::selection_at(cursor, Some(layout));
            if selected != self.selection {
                self.selection = selected;
                fx.select = Some(selected);
            }
        }
        fx
    }

    /// Recover from lost button-up events using physical key state.
    /// `held_physical` is a bitmask of buttons currently physically down.
    pub fn on_heartbeat(&mut self, held_physical: u8) -> Effects {
        let mut fx = Effects::default();
        let mut replay_click = None;
        let x_held = held_physical & (BIT_X1 | BIT_X2);
        match self.mode {
            Mode::WheelOpen if x_held == 0 => {
                self.mode = Mode::Idle;
                self.selection = None;
                self.held_mask &= !(BIT_X1 | BIT_X2);
            }
            Mode::AwaitOtherUp | Mode::WheelOpen => {
                self.held_mask &= held_physical;
                if self.mode == Mode::AwaitOtherUp && self.held_mask == 0 {
                    self.mode = Mode::Idle;
                }
            }
            Mode::PendingFirst { button } => {
                let bit = x_bit(button);
                if held_physical & bit == 0 {
                    self.mode = Mode::Idle;
                    fx.kill_chord_timer = true;
                    replay_click = Some((button, true));
                }
            }
            Mode::PassthroughHeld { button } => {
                if held_physical & x_bit(button) == 0 {
                    self.mode = Mode::Idle;
                }
            }
            Mode::Idle => {}
        }
        fx.replay_click = replay_click;
        fx
    }

}

pub fn x_bit(button: u16) -> u8 {
    if button == 1 { BIT_X1 } else { BIT_X2 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Option<SelectionLayout> {
        Some(SelectionLayout {
            top_left_x: 0.0,
            top_left_y: 0.0,
            size_px: 360.0,
            scale: 1.0,
            count: 4,
        })
    }

    #[test]
    fn single_click_replays_without_opening() {
        let mut fsm = ChordFsm::new(150);
        let down = fsm.on_x_down(1, false, (10.0, 10.0));
        assert_eq!(down.arm_chord_timer_ms, 150);
        assert!(!down.pass);
        assert_eq!(fsm.mode(), Mode::PendingFirst { button: 1 });
        let up = fsm.on_x_up(1, (10.0, 10.0), None);
        assert_eq!(up.replay_click, Some((1, true)));
        assert!(!up.open_wheel);
        assert_eq!(fsm.mode(), Mode::Idle);
    }

    #[test]
    fn chord_timeout_replays_hold() {
        let mut fsm = ChordFsm::new(150);
        fsm.on_x_down(2, false, (10.0, 10.0));
        let timeout = fsm.on_chord_timeout();
        assert_eq!(timeout.replay_click, Some((2, false)));
        assert_eq!(fsm.mode(), Mode::PassthroughHeld { button: 2 });
        let up = fsm.on_x_up(2, (10.0, 10.0), None);
        assert!(up.pass);
        assert_eq!(fsm.mode(), Mode::Idle);
    }

    #[test]
    fn blocked_first_or_second_down_passes_through() {
        let mut fsm = ChordFsm::new(150);
        assert!(fsm.on_x_down(1, true, (0.0, 0.0)).pass);
        assert_eq!(fsm.mode(), Mode::Idle);

        fsm.on_x_down(1, false, (0.0, 0.0));
        let second = fsm.on_x_down(2, true, (0.0, 0.0));
        assert!(second.pass);
        assert_eq!(second.replay_click, Some((1, false)));
        assert_eq!(fsm.mode(), Mode::PassthroughHeld { button: 1 });
        // Physical UP of button 1 must pass through exactly once (not be swallowed
        // or duplicated after the down-only replay).
        assert!(fsm.on_x_up(1, (0.0, 0.0), None).pass);
        assert_eq!(fsm.mode(), Mode::Idle);
    }

    #[test]
    fn cancel_pending_first_does_not_duplicate_button_up() {
        let mut fsm = ChordFsm::new(150);
        fsm.on_x_down(1, false, (0.0, 0.0));
        let cancel = fsm.on_cancel();
        assert_eq!(cancel.replay_click, Some((1, false)));
        assert_eq!(fsm.mode(), Mode::PassthroughHeld { button: 1 });
        assert!(fsm.on_x_up(1, (0.0, 0.0), None).pass);
        assert_eq!(fsm.mode(), Mode::Idle);
    }

    #[test]
    fn chord_selection_and_commit() {
        let mut fsm = ChordFsm::new(150);
        fsm.on_x_down(1, false, (180.0, 180.0));
        let open = fsm.on_x_down(2, false, (180.0, 180.0));
        assert!(open.open_wheel);
        assert_eq!(fsm.held_mask(), BIT_X1 | BIT_X2);
        assert_eq!(fsm.mode(), Mode::WheelOpen);

        let move_top = fsm.on_move((180.0, 80.0), layout());
        assert_eq!(move_top.select, Some(Some(0)));
        let move_right = fsm.on_move((280.0, 180.0), layout());
        assert_eq!(move_right.select, Some(Some(1)));
        let move_center = fsm.on_move((180.0, 180.0), layout());
        assert_eq!(move_center.select, Some(None));
        fsm.on_move((180.0, 80.0), layout());

        let up = fsm.on_x_up(2, (180.0, 80.0), layout());
        assert_eq!(up.finish, Some(Some(0)));
        assert_eq!(fsm.mode(), Mode::AwaitOtherUp);
        assert_eq!(fsm.held_mask(), BIT_X1);

        let other_up = fsm.on_x_up(1, (180.0, 80.0), layout());
        assert!(!other_up.pass);
        assert_eq!(fsm.mode(), Mode::Idle);
        assert_eq!(fsm.held_mask(), 0);
    }

    #[test]
    fn one_item_wheel_selects_without_movement() {
        let mut fsm = ChordFsm::new(150);
        fsm.on_x_down(1, false, (180.0, 180.0));
        fsm.on_x_down(2, false, (180.0, 180.0));
        let single = SelectionLayout {
            top_left_x: 0.0,
            top_left_y: 0.0,
            size_px: 360.0,
            scale: 1.0,
            count: 1,
        };
        let up = fsm.on_x_up(1, (180.0, 180.0), Some(single));
        assert_eq!(up.finish, Some(Some(0)));
    }

    #[test]
    fn cancel_and_heartbeat_swallow_remaining_up() {
        let mut fsm = ChordFsm::new(150);
        fsm.on_x_down(1, false, (180.0, 180.0));
        fsm.on_x_down(2, false, (180.0, 180.0));
        let cancel = fsm.on_cancel();
        assert_eq!(cancel.finish, None);
        assert_eq!(fsm.mode(), Mode::AwaitOtherUp);
        assert!(!fsm.on_x_up(1, (180.0, 180.0), None).pass);
        assert!(!fsm.on_x_up(2, (180.0, 180.0), None).pass);
        assert_eq!(fsm.mode(), Mode::Idle);

        // Lost button-up recovery: both physical keys are up.
        fsm.on_x_down(1, false, (0.0, 0.0));
        fsm.on_x_down(2, false, (0.0, 0.0));
        fsm.on_heartbeat(0);
        assert_eq!(fsm.mode(), Mode::Idle);
    }
}
