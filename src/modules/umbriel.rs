use super::{LINUX, NO_REQUIREMENTS, REPLACE_MAPPING};
use crate::model::{EmbeddedAsset, PackageManager, Platform, Target};
use crate::registry::{MappingSpec, ModuleSpec, Package, PackageSource};

const PACKAGES: &[Package] = &[
    Package {
        id: "umbriel",
        command: Some("umbriel"),
        sources: &[PackageSource {
            manager: PackageManager::Pacman,
            name: "umbriel",
        }],
    },
    Package {
        id: "noctalia",
        command: Some("noctalia"),
        sources: &[PackageSource {
            manager: PackageManager::Pacman,
            name: "noctalia",
        }],
    },
];

pub const SPEC: ModuleSpec = ModuleSpec {
    id: "umbriel",
    description: "Umbriel compositor and Noctalia shell",
    platforms: LINUX,
    default_selected: false,
    provides: None,
    requires: &["ghostty"],
    packages: PACKAGES,
    mappings: &[MappingSpec {
        platform: Platform::Linux,
        asset: EmbeddedAsset::new(
            "umbriel/config.toml",
            include_bytes!("../../modules/umbriel/config.toml"),
        ),
        target: Target::XdgConfig("umbriel/config.toml"),
        requires: NO_REQUIREMENTS,
        behavior: REPLACE_MAPPING,
    }],
    setup: None,
    secret_request: None,
    secret_bundle: None,
};
