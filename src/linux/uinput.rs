//! A real keyboard for the compositor, for the tests (`touch physical`): a uinput device. The virtual keyboard of
//! Wayland brings its own layout, and Hyprland does not apply its XKB options to it; to this one it does, as to one
//! that is plugged in. It needs to write to /dev/uinput (on Omarchy, the user of the session can).

use std::fs::{File, OpenOptions};
use std::io::Write;

use rustix::ioctl::{self, IntegerSetter, NoArg, Opcode, Setter, opcode};

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const SYN_REPORT: u16 = 0;
/// A device that belongs to no bus.
const BUS_VIRTUAL: u16 = 0x06;

/// `struct input_id` from linux/input.h.
#[repr(C)]
#[derive(Clone, Copy)]
struct InputId {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
}

/// `struct uinput_setup` from linux/uinput.h.
#[repr(C)]
#[derive(Clone, Copy)]
struct UinputSetup {
    id: InputId,
    name: [u8; 80],
    ff_effects_max: u32,
}

const UI_SET_EVBIT: Opcode = opcode::write::<i32>(b'U', 100);
const UI_SET_KEYBIT: Opcode = opcode::write::<i32>(b'U', 101);
const UI_DEV_SETUP: Opcode = opcode::write::<UinputSetup>(b'U', 3);
const UI_DEV_CREATE: Opcode = opcode::none(b'U', 1);
const UI_DEV_DESTROY: Opcode = opcode::none(b'U', 2);

/// What the compositor calls it (Hyprland: lowercase and with hyphens, «skydive-for-all-touch»).
pub const NAME: &str = "skydive-for-all touch";

pub struct RealKeyboard {
    file: File,
}

impl RealKeyboard {
    /// With the keys from `codes` (evdev codes). In addition to the first 31 (Esc, numbers, Q…D), which udev uses to
    /// identify it as a full keyboard.
    pub fn create(codes: &[u16]) -> Result<RealKeyboard, String> {
        let failed = |e: rustix::io::Errno| format!("uinput: {e}");
        let file = OpenOptions::new().write(true).open("/dev/uinput").map_err(|e| format!("uinput: {e}"))?;
        let mut setup = UinputSetup {
            id: InputId { bustype: BUS_VIRTUAL, vendor: 0x5344, product: 0x0f16, version: 1 },
            name: [0; 80],
            ff_effects_max: 0,
        };
        setup.name[..NAME.len()].copy_from_slice(NAME.as_bytes());
        // SAFETY: uinput commands with the arguments the kernel expects: an integer by value for keys and event type,
        // the full struct for the name, nothing for creation.
        unsafe {
            ioctl::ioctl(&file, IntegerSetter::<UI_SET_EVBIT>::new_usize(usize::from(EV_KEY))).map_err(failed)?;
            for code in (1u16..32).chain(codes.iter().copied()) {
                ioctl::ioctl(&file, IntegerSetter::<UI_SET_KEYBIT>::new_usize(usize::from(code))).map_err(failed)?;
            }
            ioctl::ioctl(&file, Setter::<UI_DEV_SETUP, UinputSetup>::new(setup)).map_err(failed)?;
            ioctl::ioctl(&file, NoArg::<UI_DEV_CREATE>::new()).map_err(failed)?;
        }
        Ok(RealKeyboard { file })
    }

    pub fn key(&mut self, code: u16, down: bool) -> Result<(), String> {
        self.event(EV_KEY, code, i32::from(down))?;
        self.event(EV_SYN, SYN_REPORT, 0)
    }

    fn event(&mut self, kind: u16, code: u16, value: i32) -> Result<(), String> {
        // `struct input_event`: the time (two `long`s, set by the kernel), the type, the code, and the value.
        const TIME: usize = 2 * std::mem::size_of::<usize>();
        let mut buf = [0u8; TIME + 8];
        buf[TIME..TIME + 2].copy_from_slice(&kind.to_ne_bytes());
        buf[TIME + 2..TIME + 4].copy_from_slice(&code.to_ne_bytes());
        buf[TIME + 4..TIME + 8].copy_from_slice(&value.to_ne_bytes());
        self.file.write_all(&buf).map_err(|e| format!("uinput: {e}"))
    }
}

impl Drop for RealKeyboard {
    fn drop(&mut self) {
        // SAFETY: destroys the device created by this same file.
        let _ = unsafe { ioctl::ioctl(&self.file, NoArg::<UI_DEV_DESTROY>::new()) };
    }
}
