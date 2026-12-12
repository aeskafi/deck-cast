pub mod backends;

pub use backends::{
    create_display_manager, list_displays, DisplayInfo, DisplayManager, ExtendedDisplayOutcome,
    VirtualDisplayBackend, VirtualDisplayHandle,
};
