//! HTTP Range and range mapping across a transformed header (server specification 5.24).
//!
//! The client and internal tools work in the coordinates of the decrypted file (`plain_size`).
//! The source has an encoded region `encoded_head_len` at the start, which decodes to
//! `decoded_head_len` bytes. The rest of the source is unchanged.

/// Closed byte range `start..=end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: u64,
    pub end: u64,
}

impl Span {
    pub fn len(&self) -> u64 {
        self.end - self.start + 1
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    /// Value of the `Content-Range` header.
    pub fn content_range(&self, total: u64) -> String {
        format!("bytes {}-{}/{}", self.start, self.end, total)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeRequest {
    /// Without a Range header or with an unsupported form: the whole file.
    Full,
    Partial(Span),
    /// 416 Range Not Satisfiable.
    Unsatisfiable,
}

/// Parse of the `Range` header for a file of size `size`.
/// Supports `a-b`, `a-` and `-n`. Multiple ranges at once are not supported (returns the whole file,
/// which RFC 9110 allows).
pub fn parse_range(header: Option<&str>, size: u64) -> RangeRequest {
    let Some(spec) = header.and_then(|h| h.trim().strip_prefix("bytes=")) else {
        return RangeRequest::Full;
    };
    if spec.contains(',') {
        return RangeRequest::Full;
    }
    let Some((a, b)) = spec.trim().split_once('-') else {
        return RangeRequest::Full;
    };
    let (a, b) = (a.trim(), b.trim());
    let parse = |s: &str| s.parse::<u64>().ok();
    let span = match (a.is_empty(), b.is_empty()) {
        // -n: the last n bytes
        (true, false) => {
            let Some(n) = parse(b) else {
                return RangeRequest::Full;
            };
            if n == 0 || size == 0 {
                return RangeRequest::Unsatisfiable;
            }
            Span {
                start: size.saturating_sub(n),
                end: size - 1,
            }
        }
        // a-
        (false, true) => {
            let Some(start) = parse(a) else {
                return RangeRequest::Full;
            };
            if start >= size {
                return RangeRequest::Unsatisfiable;
            }
            Span {
                start,
                end: size - 1,
            }
        }
        // a-b
        (false, false) => {
            let (Some(start), Some(end)) = (parse(a), parse(b)) else {
                return RangeRequest::Full;
            };
            if start > end {
                return RangeRequest::Full;
            }
            if start >= size {
                return RangeRequest::Unsatisfiable;
            }
            Span {
                start,
                end: end.min(size - 1),
            }
        }
        (true, true) => return RangeRequest::Full,
    };
    RangeRequest::Partial(span)
}

/// Layout of a source with a transformed header, already adjusted to the actual source size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadLayout {
    /// Size of the stored (encoded) source.
    pub source_size: u64,
    pub encoded_head_len: u64,
    pub decoded_head_len: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LayoutError {
    #[error("file is shorter than the encoded header")]
    SourceTooShort,
}

impl HeadLayout {
    /// Adjusts the layout to the source size. A file shorter than the header is acceptable only
    /// for transforms that do not change the length (the whole file is then decoded).
    pub fn new(
        source_size: u64,
        encoded_head_len: u64,
        decoded_head_len: u64,
    ) -> Result<Self, LayoutError> {
        if source_size >= encoded_head_len {
            return Ok(Self {
                source_size,
                encoded_head_len,
                decoded_head_len,
            });
        }
        if encoded_head_len == decoded_head_len {
            return Ok(Self {
                source_size,
                encoded_head_len: source_size,
                decoded_head_len: source_size,
            });
        }
        Err(LayoutError::SourceTooShort)
    }

    /// Size after the transform.
    pub fn plain_size(&self) -> u64 {
        self.source_size - self.encoded_head_len + self.decoded_head_len
    }

    /// Plan for reading a range in the coordinates of the decrypted file.
    pub fn plan(&self, span: Span) -> ReadPlan {
        let head = (span.start < self.decoded_head_len).then(|| Span {
            start: span.start,
            end: span.end.min(self.decoded_head_len - 1),
        });
        let tail = (span.end >= self.decoded_head_len).then(|| {
            let start = span.start.max(self.decoded_head_len);
            // the offset after the header shifts by the length difference
            Span {
                start: start - self.decoded_head_len + self.encoded_head_len,
                end: span.end - self.decoded_head_len + self.encoded_head_len,
            }
        });
        ReadPlan { head, tail }
    }
}

/// What to read: a slice of the decoded header and/or a passthrough from the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadPlan {
    /// Slice of the decoded header (offsets in the decoded header = offsets in the plain file).
    pub head: Option<Span>,
    /// Range in the source read unchanged.
    pub tail: Option<Span>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(start: u64, end: u64) -> Span {
        Span { start, end }
    }

    #[test]
    fn parses_range_forms() {
        let cases: &[(Option<&str>, u64, RangeRequest)] = &[
            (None, 100, RangeRequest::Full),
            (Some("bytes=0-9"), 100, RangeRequest::Partial(span(0, 9))),
            (
                Some("bytes=90-200"),
                100,
                RangeRequest::Partial(span(90, 99)),
            ),
            (Some("bytes=10-"), 100, RangeRequest::Partial(span(10, 99))),
            (Some("bytes=-30"), 100, RangeRequest::Partial(span(70, 99))),
            (Some("bytes=-500"), 100, RangeRequest::Partial(span(0, 99))),
            (Some("bytes=100-"), 100, RangeRequest::Unsatisfiable),
            (Some("bytes=-0"), 100, RangeRequest::Unsatisfiable),
            (Some("bytes=0-"), 0, RangeRequest::Unsatisfiable),
            (Some("bytes=0-1,5-6"), 100, RangeRequest::Full),
            (Some("bytes=9-1"), 100, RangeRequest::Full),
            (Some("items=0-1"), 100, RangeRequest::Full),
            (Some("bytes=abc-"), 100, RangeRequest::Full),
        ];
        for (header, size, expected) in cases {
            assert_eq!(
                parse_range(*header, *size),
                *expected,
                "{header:?} / {size}"
            );
        }
    }

    /// Source 10,000 B, header 1024 B with no length change.
    fn same_len() -> HeadLayout {
        HeadLayout::new(10_000, 1024, 1024).unwrap()
    }

    /// Source 10,016 B, encoded header 1040 B (16 B extra) → decoded 1024 B.
    fn longer() -> HeadLayout {
        HeadLayout::new(10_016, 1040, 1024).unwrap()
    }

    #[test]
    fn plain_size() {
        assert_eq!(same_len().plain_size(), 10_000);
        assert_eq!(longer().plain_size(), 10_000);
    }

    #[test]
    fn plans_for_same_length_head() {
        let l = same_len();
        let cases = [
            // whole file
            (span(0, 9_999), Some(span(0, 1023)), Some(span(1024, 9_999))),
            // inside the header
            (span(10, 20), Some(span(10, 20)), None),
            // across the header boundary
            (
                span(1000, 2000),
                Some(span(1000, 1023)),
                Some(span(1024, 2000)),
            ),
            // exactly on the boundary
            (
                span(1023, 1024),
                Some(span(1023, 1023)),
                Some(span(1024, 1024)),
            ),
            // after the header
            (span(5000, 5999), None, Some(span(5000, 5999))),
        ];
        for (req, head, tail) in cases {
            assert_eq!(l.plan(req), ReadPlan { head, tail }, "{req:?}");
        }
    }

    #[test]
    fn plans_shift_offsets_when_length_differs() {
        let l = longer();
        let cases = [
            (
                span(0, 9_999),
                Some(span(0, 1023)),
                Some(span(1040, 10_015)),
            ),
            (span(10, 20), Some(span(10, 20)), None),
            (
                span(1000, 2000),
                Some(span(1000, 1023)),
                Some(span(1040, 2016)),
            ),
            (span(5000, 5999), None, Some(span(5016, 6015))),
        ];
        for (req, head, tail) in cases {
            assert_eq!(l.plan(req), ReadPlan { head, tail }, "{req:?}");
        }
    }

    #[test]
    fn suffix_and_open_ranges_map_through_layout() {
        let l = longer();
        let RangeRequest::Partial(suffix) = parse_range(Some("bytes=-500"), l.plain_size()) else {
            panic!()
        };
        assert_eq!(
            l.plan(suffix),
            ReadPlan {
                head: None,
                tail: Some(span(9_516, 10_015))
            }
        );
        let RangeRequest::Partial(open) = parse_range(Some("bytes=1000-"), l.plain_size()) else {
            panic!()
        };
        assert_eq!(
            l.plan(open),
            ReadPlan {
                head: Some(span(1000, 1023)),
                tail: Some(span(1040, 10_015))
            }
        );
    }

    #[test]
    fn short_and_empty_sources() {
        // shorter than the header, length unchanged: the whole file is decoded
        let short = HeadLayout::new(100, 1024, 1024).unwrap();
        assert_eq!(short.plain_size(), 100);
        assert_eq!(
            short.plan(span(0, 99)),
            ReadPlan {
                head: Some(span(0, 99)),
                tail: None
            }
        );
        // empty file: no range is satisfiable
        let empty = HeadLayout::new(0, 1024, 1024).unwrap();
        assert_eq!(empty.plain_size(), 0);
        assert_eq!(
            parse_range(Some("bytes=0-"), 0),
            RangeRequest::Unsatisfiable
        );
        // for a length-changing transform a shorter file is an error
        assert_eq!(
            HeadLayout::new(100, 1040, 1024),
            Err(LayoutError::SourceTooShort)
        );
    }
}
