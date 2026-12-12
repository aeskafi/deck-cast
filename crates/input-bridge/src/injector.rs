use anyhow::{anyhow, Result};
use deckcast_protocol::{MouseButton, RemoteInputEvent};
use std::process::Command;
use tracing::{debug, warn};

#[derive(Debug, Clone)]
pub struct InputInjectorStatus {
    pub backend_name: String,
    pub available: bool,
    pub permission_hint: Option<String>,
}

/// Cross-platform trait for injecting remote keyboard & mouse events on the Host.
pub trait InputInjector: Send {
    fn name(&self) -> &'static str;
    fn is_available(&self) -> bool;
    fn inject(&mut self, event: &RemoteInputEvent, screen_w: u32, screen_h: u32) -> Result<()>;
}

/// Pure-Rust Linux `/dev/uinput` virtual absolute pointer + keyboard device.
#[cfg(target_os = "linux")]
pub struct LinuxUinputInjector {
    fd: i32,
}

#[cfg(target_os = "linux")]
mod linux_uinput {
    use super::*;
    use std::ffi::CString;
    use std::mem::zeroed;

    // Linux input event constants from <linux/input-event-codes.h> & <linux/uinput.h>
    const EV_SYN: u16 = 0x00;
    const EV_KEY: u16 = 0x01;
    const EV_REL: u16 = 0x02;
    const EV_ABS: u16 = 0x03;
    const SYN_REPORT: u16 = 0;

    const ABS_X: u16 = 0x00;
    const ABS_Y: u16 = 0x01;
    const REL_WHEEL: u16 = 0x08;
    const REL_HWHEEL: u16 = 0x06;

    const BTN_LEFT: u16 = 0x110;
    const BTN_RIGHT: u16 = 0x111;
    const BTN_MIDDLE: u16 = 0x112;

    const UI_DEV_CREATE: libc::c_ulong = 0x5501;
    const UI_DEV_DESTROY: libc::c_ulong = 0x5502;
    const UI_DEV_SETUP: libc::c_ulong = 0x405c_5503;
    const UI_ABS_SETUP: libc::c_ulong = 0x401c_5504;
    const UI_SET_EVBIT: libc::c_ulong = 0x4004_5564;
    const UI_SET_KEYBIT: libc::c_ulong = 0x4004_5565;
    const UI_SET_RELBIT: libc::c_ulong = 0x4004_5566;
    const UI_SET_ABSBIT: libc::c_ulong = 0x4004_5567;

    const ABS_MAX_COORD: i32 = 32767;

    #[repr(C)]
    struct InputId {
        bustype: u16,
        vendor: u16,
        product: u16,
        version: u16,
    }

    #[repr(C)]
    struct UinputSetup {
        id: InputId,
        name: [libc::c_char; 80],
        ff_effects_max: u32,
    }

    #[repr(C)]
    struct InputAbsinfo {
        value: i32,
        minimum: i32,
        maximum: i32,
        fuzz: i32,
        flat: i32,
        resolution: i32,
    }

    #[repr(C)]
    struct UinputAbsSetup {
        code: u16,
        absinfo: InputAbsinfo,
    }

    #[repr(C)]
    struct InputEvent {
        tv_sec: libc::time_t,
        tv_usec: libc::suseconds_t,
        type_: u16,
        code: u16,
        value: i32,
    }

    impl LinuxUinputInjector {
        pub fn try_new() -> Result<Self> {
            let path = CString::new("/dev/uinput").unwrap();
            let fd = unsafe { libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK) };
            if fd < 0 {
                return Err(anyhow!("cannot open /dev/uinput (permission denied)"));
            }

            unsafe {
                libc::ioctl(fd, UI_SET_EVBIT as _, EV_KEY as libc::c_int);
                libc::ioctl(fd, UI_SET_EVBIT as _, EV_ABS as libc::c_int);
                libc::ioctl(fd, UI_SET_EVBIT as _, EV_REL as libc::c_int);

                for btn in [BTN_LEFT, BTN_RIGHT, BTN_MIDDLE] {
                    libc::ioctl(fd, UI_SET_KEYBIT as _, btn as libc::c_int);
                }
                for key in 1u16..=125u16 {
                    libc::ioctl(fd, UI_SET_KEYBIT as _, key as libc::c_int);
                }
                libc::ioctl(fd, UI_SET_ABSBIT as _, ABS_X as libc::c_int);
                libc::ioctl(fd, UI_SET_ABSBIT as _, ABS_Y as libc::c_int);
                libc::ioctl(fd, UI_SET_RELBIT as _, REL_WHEEL as libc::c_int);
                libc::ioctl(fd, UI_SET_RELBIT as _, REL_HWHEEL as libc::c_int);

                for axis in [ABS_X, ABS_Y] {
                    let abs_setup = UinputAbsSetup {
                        code: axis,
                        absinfo: InputAbsinfo {
                            value: 0,
                            minimum: 0,
                            maximum: ABS_MAX_COORD,
                            fuzz: 0,
                            flat: 0,
                            resolution: 0,
                        },
                    };
                    libc::ioctl(fd, UI_ABS_SETUP as _, &abs_setup);
                }

                let mut setup: UinputSetup = zeroed();
                setup.id.bustype = 0x03; // BUS_USB
                setup.id.vendor = 0x1209;
                setup.id.product = 0xDC01;
                setup.id.version = 1;
                let dev_name = b"DeckCast Virtual Input\0";
                for (i, &b) in dev_name.iter().enumerate() {
                    setup.name[i] = b as libc::c_char;
                }

                if libc::ioctl(fd, UI_DEV_SETUP as _, &setup) < 0
                    || libc::ioctl(fd, UI_DEV_CREATE as _) < 0
                {
                    libc::close(fd);
                    return Err(anyhow!("uinput device creation ioctl failed"));
                }
            }

            Ok(Self { fd })
        }

        fn emit(&self, type_: u16, code: u16, value: i32) -> Result<()> {
            let ev = InputEvent {
                tv_sec: 0,
                tv_usec: 0,
                type_,
                code,
                value,
            };
            let ptr = (&ev as *const InputEvent) as *const libc::c_void;
            let written = unsafe { libc::write(self.fd, ptr, std::mem::size_of::<InputEvent>()) };
            if written < 0 {
                return Err(anyhow!("uinput write failed"));
            }
            Ok(())
        }

        fn syn(&self) -> Result<()> {
            self.emit(EV_SYN, SYN_REPORT, 0)
        }
    }

    impl InputInjector for LinuxUinputInjector {
        fn name(&self) -> &'static str {
            "Linux uinput (Native Kernel Input)"
        }

        fn is_available(&self) -> bool {
            self.fd >= 0
        }

        fn inject(&mut self, event: &RemoteInputEvent, _w: u32, _h: u32) -> Result<()> {
            match event {
                RemoteInputEvent::MouseMove { x_norm, y_norm } => {
                    let x = (x_norm.clamp(0.0, 1.0) * ABS_MAX_COORD as f32) as i32;
                    let y = (y_norm.clamp(0.0, 1.0) * ABS_MAX_COORD as f32) as i32;
                    self.emit(EV_ABS, ABS_X, x)?;
                    self.emit(EV_ABS, ABS_Y, y)?;
                    self.syn()?;
                }
                RemoteInputEvent::MouseButton { button, pressed } => {
                    let code = match button {
                        MouseButton::Left => BTN_LEFT,
                        MouseButton::Right => BTN_RIGHT,
                        MouseButton::Middle => BTN_MIDDLE,
                    };
                    self.emit(EV_KEY, code, if *pressed { 1 } else { 0 })?;
                    self.syn()?;
                }
                RemoteInputEvent::MouseScroll { dx, dy } => {
                    if dy.abs() > 0.01 {
                        self.emit(EV_REL, REL_WHEEL, if *dy > 0.0 { 1 } else { -1 })?;
                    }
                    if dx.abs() > 0.01 {
                        self.emit(EV_REL, REL_HWHEEL, if *dx > 0.0 { 1 } else { -1 })?;
                    }
                    self.syn()?;
                }
                RemoteInputEvent::Key { key_name, pressed } => {
                    if let Some(code) = map_key_name_to_linux_code(key_name) {
                        self.emit(EV_KEY, code, if *pressed { 1 } else { 0 })?;
                        self.syn()?;
                    } else {
                        debug!("Unmapped remote key: {key_name}");
                    }
                }
            }
            Ok(())
        }
    }

    impl Drop for LinuxUinputInjector {
        fn drop(&mut self) {
            if self.fd >= 0 {
                unsafe {
                    libc::ioctl(self.fd, UI_DEV_DESTROY as _);
                    libc::close(self.fd);
                }
            }
        }
    }
}

pub fn map_key_name_to_linux_code(name: &str) -> Option<u16> {
    match name {
        "Escape" => Some(1),
        "Num1" | "1" => Some(2),
        "Num2" | "2" => Some(3),
        "Num3" | "3" => Some(4),
        "Num4" | "4" => Some(5),
        "Num5" | "5" => Some(6),
        "Num6" | "6" => Some(7),
        "Num7" | "7" => Some(8),
        "Num8" | "8" => Some(9),
        "Num9" | "9" => Some(10),
        "Num0" | "0" => Some(11),
        "Minus" => Some(12),
        "Equals" => Some(13),
        "Backspace" => Some(14),
        "Tab" => Some(15),
        "Q" => Some(16),
        "W" => Some(17),
        "E" => Some(18),
        "R" => Some(19),
        "T" => Some(20),
        "Y" => Some(21),
        "U" => Some(22),
        "I" => Some(23),
        "O" => Some(24),
        "P" => Some(25),
        "Enter" => Some(28),
        "A" => Some(30),
        "S" => Some(31),
        "D" => Some(32),
        "F" => Some(33),
        "G" => Some(34),
        "H" => Some(35),
        "J" => Some(36),
        "K" => Some(37),
        "L" => Some(38),
        "Z" => Some(44),
        "X" => Some(45),
        "C" => Some(46),
        "V" => Some(47),
        "B" => Some(48),
        "N" => Some(49),
        "M" => Some(50),
        "Space" => Some(57),
        "F1" => Some(59),
        "F2" => Some(60),
        "F3" => Some(61),
        "F4" => Some(62),
        "F5" => Some(63),
        "F6" => Some(64),
        "F7" => Some(65),
        "F8" => Some(66),
        "F9" => Some(67),
        "F10" => Some(68),
        "F11" => Some(87),
        "F12" => Some(88),
        "ArrowUp" => Some(103),
        "ArrowLeft" => Some(105),
        "ArrowRight" => Some(106),
        "ArrowDown" => Some(108),
        "Delete" => Some(111),
        _ => None,
    }
}

pub struct XdotoolInjector;

impl XdotoolInjector {
    pub fn available() -> bool {
        std::env::var("DISPLAY").is_ok()
            && Command::new("which")
                .arg("xdotool")
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
    }
}

impl InputInjector for XdotoolInjector {
    fn name(&self) -> &'static str {
        "X11 xdotool Fallback"
    }

    fn is_available(&self) -> bool {
        Self::available()
    }

    fn inject(&mut self, event: &RemoteInputEvent, w: u32, h: u32) -> Result<()> {
        match event {
            RemoteInputEvent::MouseMove { x_norm, y_norm } => {
                let x = (x_norm.clamp(0.0, 1.0) * w as f32) as i32;
                let y = (y_norm.clamp(0.0, 1.0) * h as f32) as i32;
                let _ = Command::new("xdotool")
                    .args(["mousemove", &x.to_string(), &y.to_string()])
                    .output();
            }
            RemoteInputEvent::MouseButton { button, pressed } => {
                let btn = match button {
                    MouseButton::Left => "1",
                    MouseButton::Middle => "2",
                    MouseButton::Right => "3",
                };
                let act = if *pressed { "mousedown" } else { "mouseup" };
                let _ = Command::new("xdotool").args([act, btn]).output();
            }
            RemoteInputEvent::MouseScroll { dy, .. } => {
                let btn = if *dy > 0.0 { "4" } else { "5" };
                let _ = Command::new("xdotool").args(["click", btn]).output();
            }
            RemoteInputEvent::Key { key_name, pressed } => {
                let act = if *pressed { "keydown" } else { "keyup" };
                let _ = Command::new("xdotool").args([act, key_name]).output();
            }
        }
        Ok(())
    }
}

pub struct NoopInputInjector;

impl InputInjector for NoopInputInjector {
    fn name(&self) -> &'static str {
        "Unavailable (Read-Only)"
    }

    fn is_available(&self) -> bool {
        false
    }

    fn inject(&mut self, _event: &RemoteInputEvent, _w: u32, _h: u32) -> Result<()> {
        warn!("Remote input event ignored: no writable input backend (/dev/uinput or xdotool)");
        Ok(())
    }
}

pub fn create_input_injector() -> (Box<dyn InputInjector>, InputInjectorStatus) {
    #[cfg(target_os = "linux")]
    {
        if let Ok(uinput) = LinuxUinputInjector::try_new() {
            let status = InputInjectorStatus {
                backend_name: uinput.name().into(),
                available: true,
                permission_hint: None,
            };
            return (Box::new(uinput), status);
        }
        if XdotoolInjector::available() {
            let inj = XdotoolInjector;
            let status = InputInjectorStatus {
                backend_name: inj.name().into(),
                available: true,
                permission_hint: Some("Using X11 xdotool; enable /dev/uinput for Wayland & lower latency".into()),
            };
            return (Box::new(inj), status);
        }
    }

    (
        Box::new(NoopInputInjector),
        InputInjectorStatus {
            backend_name: "Disabled".into(),
            available: false,
            permission_hint: Some(
                "Add user to input group and udev rule for /dev/uinput to allow remote mouse/keyboard control.".into(),
            ),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_standard_keys_to_linux_evdev_codes() {
        assert_eq!(map_key_name_to_linux_code("Enter"), Some(28));
        assert_eq!(map_key_name_to_linux_code("Escape"), Some(1));
        assert_eq!(map_key_name_to_linux_code("Space"), Some(57));
        assert_eq!(map_key_name_to_linux_code("A"), Some(30));
    }
}
