use super::{
    CROSS_PLATFORM, NO_REQUIREMENTS, REPLACE_MAPPING, REQUIRES_BASH, REQUIRES_POWERSHELL,
    REQUIRES_ZSH,
};
use crate::model::{EmbeddedAsset, PackageManager, Platform, Target};
use crate::registry::{MappingSpec, ModuleSpec, Package, PackageSource};

const ZOXIDE_PACKAGES: &[Package] = &[Package {
    id: "zoxide",
    command: Some("zoxide"),
    sources: &[
        PackageSource {
            manager: PackageManager::Apt,
            name: "zoxide",
        },
        PackageSource {
            manager: PackageManager::Dnf,
            name: "zoxide",
        },
        PackageSource {
            manager: PackageManager::Pacman,
            name: "zoxide",
        },
        PackageSource {
            manager: PackageManager::Brew,
            name: "zoxide",
        },
        PackageSource {
            manager: PackageManager::Mise,
            name: "zoxide",
        },
        PackageSource {
            manager: PackageManager::Winget,
            name: "ajeetdsouza.zoxide",
        },
        PackageSource {
            manager: PackageManager::Scoop,
            name: "zoxide",
        },
    ],
}];

const ZOXIDE_SH_ASSET: EmbeddedAsset = EmbeddedAsset::new(
    "zoxide/40-zoxide.sh",
    include_bytes!("../../modules/zoxide/40-zoxide.sh"),
);
const ZOXIDE_POWERSHELL_ASSET: EmbeddedAsset = EmbeddedAsset::new(
    "zoxide/powershell/40-zoxide.ps1",
    include_bytes!("../../modules/zoxide/powershell/40-zoxide.ps1"),
);

const ZOXIDE_MAPPINGS: &[MappingSpec] = &[
    MappingSpec {
        platform: Platform::Linux,
        asset: ZOXIDE_SH_ASSET,
        target: Target::Home(".config/bashrc.d/40-zoxide.bash"),
        requires: REQUIRES_BASH,
        behavior: REPLACE_MAPPING,
    },
    MappingSpec {
        platform: Platform::Linux,
        asset: ZOXIDE_SH_ASSET,
        target: Target::Home(".config/zshrc.d/40-zoxide.zsh"),
        requires: REQUIRES_ZSH,
        behavior: REPLACE_MAPPING,
    },
    MappingSpec {
        platform: Platform::Windows,
        asset: ZOXIDE_POWERSHELL_ASSET,
        target: Target::ProfileSibling("Profile.d/40-zoxide.ps1"),
        requires: REQUIRES_POWERSHELL,
        behavior: REPLACE_MAPPING,
    },
];

pub const SPEC: ModuleSpec = ModuleSpec {
    id: "zoxide",
    description: "zoxide directory jumping",
    platforms: CROSS_PLATFORM,
    default_selected: false,
    provides: None,
    requires: NO_REQUIREMENTS,
    packages: ZOXIDE_PACKAGES,
    mappings: ZOXIDE_MAPPINGS,
    setup: None,
    secret_request: None,
    secret_bundle: None,
};
