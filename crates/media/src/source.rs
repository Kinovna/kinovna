//! A source prepared for reading: provider + stored source + optional transform.
//! The core (stream, HLS, analysis) works only with this type, never with a concrete provider.

use std::sync::Arc;

use kinovna_domain::range::Span;
use kinovna_extensions::source::{
    ByteRange, ByteStream, FfmpegInput, SourceProvider, StoredSource,
};
use kinovna_extensions::{ExtError, ExtResult};

use crate::transformed::TransformedSource;

pub struct ResolvedSource {
    pub provider: Arc<dyn SourceProvider>,
    pub stored: StoredSource,
    pub transform: Option<TransformedSource>,
}

impl ResolvedSource {
    /// Size of the data the client receives (after the transform).
    pub async fn plain_size(&self) -> ExtResult<u64> {
        match &self.transform {
            Some(t) => t.plain_size(&self.stored).await,
            None => self
                .stored
                .size
                .ok_or_else(|| ExtError::Invalid("source size is unknown".into())),
        }
    }

    /// Reads a range in the coordinates of the resulting file (`None` = whole).
    pub async fn open(&self, span: Option<Span>) -> ExtResult<ByteStream> {
        match &self.transform {
            Some(t) => t.open(&self.stored, span).await,
            None => {
                let range = span.map(|s| ByteRange {
                    start: s.start,
                    end: Some(s.end),
                });
                self.provider.open(&self.stored, range).await
            }
        }
    }

    /// Input for tools if it can be passed directly (a local file without a transform).
    /// `None` = tools must read through the internal source endpoint (server specification 5.24).
    /// Network sources always go through the endpoint: headers stay on the server and SSRF protection
    /// (also after a redirect) is provided only by the server HTTP client, not ffmpeg.
    pub fn direct_input(&self) -> ExtResult<Option<FfmpegInput>> {
        if self.transform.is_some() {
            return Ok(None);
        }
        let input = self.provider.ffmpeg_input(&self.stored)?;
        Ok((!input.is_network && input.pre_input_args.is_empty()).then_some(input))
    }
}
