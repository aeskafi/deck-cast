/// Pure-Rust Linux joystick / Steam Deck gamepad event poller (`/dev/input/js*`).
/// Works in SteamOS Gaming Mode (gamescope / Steam Input) and Desktop Mode with zero C library deps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GamepadAction {
    Up,
    Down,
    Left,
    Right,
    Confirm,
    Back,
    ToggleMode,
    ToggleFullscreen,
    ToggleHud,
}

pub struct GamepadPoller {
    #[cfg(target_os = "linux")]
    fd: Option<i32>,
    #[cfg(target_os = "linux")]
    last_scan: std::time::Instant,
}

impl Default for GamepadPoller {
    fn default() -> Self {
        Self::new()
    }
}

impl GamepadPoller {
    pub fn new() -> Self {
        #[cfg(target_os = "linux")]
        {
            let mut poller = Self {
                fd: None,
                last_scan: std::time::Instant::now() - std::time::Duration::from_secs(10),
            };
            poller.try_open_first_device();
            poller
        }
        #[cfg(not(target_os = "linux"))]
        {
            Self {}
        }
    }

    pub fn is_connected(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.fd.is_some()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    #[cfg(target_os = "linux")]
    fn try_open_first_device(&mut self) {
        if self.fd.is_some() {
            return;
        }
        if self.last_scan.elapsed() < std::time::Duration::from_secs(3) {
            return;
        }
        self.last_scan = std::time::Instant::now();
        for idx in 0..4 {
            let path = format!("/dev/input/js{idx}\0");
            let fd = unsafe {
                libc::open(
                    path.as_ptr() as *const libc::c_char,
                    libc::O_RDONLY | libc::O_NONBLOCK,
                )
            };
            if fd >= 0 {
                self.fd = Some(fd);
                break;
            }
        }
    }

    pub fn poll_actions(&mut self) -> Vec<GamepadAction> {
        #[cfg(target_os = "linux")]
        {
            self.try_open_first_device();
            let Some(fd) = self.fd else {
                return Vec::new();
            };

            #[repr(C)]
            #[derive(Default)]
            struct JsEvent {
                time: u32,
                value: i16,
                type_: u8,
                number: u8,
            }

            const JS_EVENT_BUTTON: u8 = 0x01;
            const JS_EVENT_AXIS: u8 = 0x02;
            const JS_EVENT_INIT: u8 = 0x80;

            let mut actions = Vec::new();
            let mut ev = JsEvent::default();

            loop {
                let n = unsafe {
                    libc::read(
                        fd,
                        (&mut ev as *mut JsEvent) as *mut libc::c_void,
                        std::mem::size_of::<JsEvent>(),
                    )
                };
                if n != std::mem::size_of::<JsEvent>() as isize {
                    if n == 0 {
                        unsafe { libc::close(fd) };
                        self.fd = None;
                    }
                    break;
                }
                if (ev.type_ & JS_EVENT_INIT) != 0 {
                    continue;
                }
                let kind = ev.type_ & !JS_EVENT_INIT;
                if kind == JS_EVENT_BUTTON && ev.value == 1 {
                    match ev.number {
                        0 => actions.push(GamepadAction::Confirm),         // A
                        1 => actions.push(GamepadAction::Back),            // B
                        2 => actions.push(GamepadAction::ToggleFullscreen),// X
                        3 => actions.push(GamepadAction::ToggleHud),       // Y
                        4 | 5 => actions.push(GamepadAction::ToggleMode),  // LB / RB
                        _ => {}
                    }
                } else if kind == JS_EVENT_AXIS {
                    // D-pad axes (typically 6/7) or left stick (0/1)
                    if ev.number == 6 || ev.number == 0 {
                        if ev.value < -20000 {
                            actions.push(GamepadAction::Left);
                        } else if ev.value > 20000 {
                            actions.push(GamepadAction::Right);
                        }
                    } else if ev.number == 7 || ev.number == 1 {
                        if ev.value < -20000 {
                            actions.push(GamepadAction::Up);
                        } else if ev.value > 20000 {
                            actions.push(GamepadAction::Down);
                        }
                    }
                }
            }
            actions
        }
        #[cfg(not(target_os = "linux"))]
        {
            Vec::new()
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for GamepadPoller {
    fn drop(&mut self) {
        if let Some(fd) = self.fd.take() {
            unsafe { libc::close(fd) };
        }
    }
}
