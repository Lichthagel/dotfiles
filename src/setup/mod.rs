pub mod http;
pub mod jsonc;
pub mod providers;

use std::path::Path;

use crate::error::Result;
use crate::file_review::{FileProgress, ReplacementReview};
use crate::packages::CommandRunner;
use crate::platform::PlatformOps;
use crate::secrets::{SecretMode, SecretValues};

pub use http::HttpClient;

pub struct SetupContext<'a> {
    pub platform: &'a dyn PlatformOps,
    pub runner: &'a dyn CommandRunner,
    pub http: &'a dyn HttpClient,
    pub secrets: Option<&'a SecretValues>,
    pub file_review: Option<&'a dyn ReplacementReview>,
}

impl SetupContext<'_> {
    pub(crate) fn checkpoint(&self) -> Result<()> {
        if let Some(review) = self.file_review {
            review.checkpoint()?;
        }
        Ok(())
    }

    pub(crate) fn file_progress(&self, progress: FileProgress<'_>) {
        if let Some(review) = self.file_review {
            review.file_progress(progress);
        }
    }

    pub(crate) fn apply_file(&self, target: &Path, bytes: &[u8], private: bool) -> Result<()> {
        self.file_progress(FileProgress::Started(target));
        let applied = if private {
            self.platform.ensure_private_file(target, bytes)?
        } else {
            self.platform.ensure_file(target, bytes)?
        };
        self.file_progress(FileProgress::Applied(&applied));
        Ok(())
    }
}

pub struct SetupProbeContext<'a> {
    pub platform: &'a dyn PlatformOps,
    pub runner: &'a dyn CommandRunner,
}

pub type SetupHandler = for<'a> fn(&SetupContext<'a>) -> Result<()>;
pub type SecretRequestHandler = for<'a> fn(&SetupProbeContext<'a>) -> Result<Option<SecretMode>>;
