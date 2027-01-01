use super::{LINUX, NO_REQUIREMENTS};
use crate::model::PackageManager;
use crate::registry::{ModuleSpec, Package, PackageSource};

pub const SPEC: ModuleSpec = ModuleSpec {
    id: "ghostty",
    description: "Ghostty terminal emulator",
    platforms: LINUX,
    default_selected: false,
    provides: None,
    requires: NO_REQUIREMENTS,
    packages: &[Package {
        id: "ghostty",
        command: Some("ghostty"),
        sources: &[PackageSource {
            manager: PackageManager::Pacman,
            name: "ghostty",
        }],
    }],
    mappings: &[],
    setup: None,
    secret_request: None,
    secret_bundle: None,
};
