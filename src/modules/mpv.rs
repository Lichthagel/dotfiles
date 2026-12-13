use super::{CROSS_PLATFORM, NO_REQUIREMENTS, REPLACE_MAPPING};
use crate::model::{EmbeddedAsset, PackageManager, Platform, Target};
use crate::registry::{MappingBehavior, MappingSpec, ModuleSpec, Package, PackageSource};

const MPV_PACKAGES: &[Package] = &[Package {
    id: "mpv",
    command: Some("mpv"),
    sources: &[
        PackageSource {
            manager: PackageManager::Apt,
            name: "mpv",
        },
        PackageSource {
            manager: PackageManager::Dnf,
            name: "mpv",
        },
        PackageSource {
            manager: PackageManager::Pacman,
            name: "mpv",
        },
        PackageSource {
            manager: PackageManager::Brew,
            name: "mpv",
        },
        PackageSource {
            manager: PackageManager::Winget,
            name: "shinchiro.mpv",
        },
        PackageSource {
            manager: PackageManager::Scoop,
            name: "mpv",
        },
    ],
}];

macro_rules! mpv_mappings {
    ($($source:literal => $destination:literal, $behavior:expr;)*) => {
        &[$(
            mpv_mapping!(Linux, XdgConfig, $source, $destination, $behavior),
            mpv_mapping!(Windows, RoamingAppData, $source, $destination, $behavior),
        )*]
    };
}

macro_rules! mpv_mapping {
    ($platform:ident, $target:ident, $source:literal, $destination:literal, $behavior:expr) => {
        MappingSpec {
            platform: Platform::$platform,
            asset: EmbeddedAsset::new(
                concat!("mpv/", $source),
                include_bytes!(concat!("../../modules/mpv/", $source)),
            ),
            target: Target::$target(concat!("mpv/", $destination)),
            requires: NO_REQUIREMENTS,
            behavior: $behavior,
        }
    };
}

const MPV_MAPPINGS: &[MappingSpec] = mpv_mappings! {
    "local.conf.example" => "local.conf", MappingBehavior::CreateIfMissing;
    "mpv.conf" => "mpv.conf", REPLACE_MAPPING;
    "input.conf" => "input.conf", REPLACE_MAPPING;
    "menu.conf" => "menu.conf", REPLACE_MAPPING;
    "script-opts/uosc.conf" => "script-opts/uosc.conf", REPLACE_MAPPING;
    "script-opts/osc.conf" => "script-opts/osc.conf", REPLACE_MAPPING;
    "script-opts/blur_edges.conf" => "script-opts/blur_edges.conf", REPLACE_MAPPING;
    "local-scripts/uosc-availability.lua" => "scripts/uosc-availability.lua", REPLACE_MAPPING;
};

pub const SPEC: ModuleSpec = ModuleSpec {
    id: "mpv",
    description: "mpv media player",
    platforms: CROSS_PLATFORM,
    default_selected: false,
    provides: None,
    requires: NO_REQUIREMENTS,
    packages: MPV_PACKAGES,
    mappings: MPV_MAPPINGS,
    setup: None,
    secret_request: None,
    secret_bundle: None,
};
