use super::{Mode, echo_delimiters, find_ascii, skip_horizontal, take_while, word};

const MISSING: u32 = u32::MAX;

#[derive(Clone, Copy)]
pub(super) enum Scan {
    Paren,
    Bracket,
    Brace,
    Echo,
    Legacy,
    Raw,
    OpaqueEcho,
    OpaqueLegacy,
    OpaqueRaw,
    Single,
    Double,
    Backtick,
    Line,
    Block,
    Code,
    AttributeSingle,
    AttributeDouble,
    Tag,
}

const STATES: [Scan; 18] = [
    Scan::Paren,
    Scan::Bracket,
    Scan::Brace,
    Scan::Echo,
    Scan::Legacy,
    Scan::Raw,
    Scan::OpaqueEcho,
    Scan::OpaqueLegacy,
    Scan::OpaqueRaw,
    Scan::Single,
    Scan::Double,
    Scan::Backtick,
    Scan::Line,
    Scan::Block,
    Scan::Code,
    Scan::AttributeSingle,
    Scan::AttributeDouble,
    Scan::Tag,
];

/// Closing positions for a suffix, indexed by scanner state. After a failed
/// forward scan the lexer still needs to recognize valid nested openers.
/// Starting one scan at each byte would repeatedly visit the same suffix.
#[derive(Default)]
pub(super) struct Ends {
    start: usize,
    failed: bool,
    no_closer: [bool; STATES.len()],
    suffix: Vec<[u32; STATES.len()]>,
}

impl Ends {
    pub(super) fn find(
        &mut self,
        source: &[u8],
        at: usize,
        scan: Scan,
        mode: Mode,
        forward: impl FnOnce() -> Option<usize>,
    ) -> Option<usize> {
        if self.suffix.is_empty() {
            if self.no_closer[scan as usize] {
                return None;
            }
            if let Some(end) = forward() {
                return Some(end);
            }
            if source.len() - at <= 128 {
                return None;
            }
            if let Some(closer) = scan.closer()
                && find_ascii(source, at, closer, matches!(scan, Scan::Code)).is_none()
            {
                self.no_closer[scan as usize] = true;
                return None;
            }
            if !std::mem::replace(&mut self.failed, true) {
                return None;
            }
            *self = Self::index(source, at, mode);
        }
        let end = self.suffix[at - self.start][scan as usize];
        (end != MISSING).then_some(end as usize)
    }

    fn index(source: &[u8], start: usize, mode: Mode) -> Self {
        let mut suffix = vec![[MISSING; STATES.len()]; source.len() - start + 1];
        for at in (start..source.len()).rev() {
            let rest = &source[at..];
            let byte = rest[0];
            let next = |at: usize, scan: Scan| {
                suffix
                    .get(at - start)
                    .map_or(MISSING, |row| row[scan as usize])
            };
            let after = |at: usize, scan: Scan, width: usize| {
                let end = next(at, scan);
                (end != MISSING).then(|| end as usize + width)
            };
            let echo = echo_delimiters(rest).map(|(_, open, close)| {
                (
                    at + open,
                    Self::echo_scan(close, mode == Mode::Lossless),
                    close.len(),
                )
            });
            let comment = |php| {
                if rest.starts_with(b"//") || php && byte == b'#' {
                    Some(after(at + 1, Scan::Line, 0).unwrap_or(source.len()))
                } else if rest.starts_with(b"/*") {
                    Some(after(at + 2, Scan::Block, 2).unwrap_or(source.len()))
                } else {
                    None
                }
            };
            let quote = |php| match byte {
                b'\'' => Some(Scan::Single),
                b'"' => Some(Scan::Double),
                0x60 if php => Some(Scan::Backtick),
                _ => None,
            };
            let inline_paren = if byte == b'@' {
                let name_at = at + 1;
                let name_end = take_while(source, name_at, word);
                let name = &source[name_at..name_end];
                if name.eq_ignore_ascii_case(b"class") || name.eq_ignore_ascii_case(b"style") {
                    let args = skip_horizontal(source, name_end);
                    (source.get(args) == Some(&b'(')).then_some(args)
                } else {
                    None
                }
            } else {
                None
            };
            let at_u32 = at as u32;
            use Scan::*;
            let row = STATES.map(|scan| {
                let step = |at| next(at, scan);
                let resume = |at: Option<usize>| at.map_or(MISSING, step);
                match scan {
                    Single | Double | Backtick => {
                        let close = match scan {
                            Single => b'\'',
                            Double => b'"',
                            _ => 0x60,
                        };
                        if byte == close {
                            at_u32
                        } else {
                            step(at + if byte == b'\\' { 2 } else { 1 })
                        }
                    }
                    Line if matches!(byte, b'\r' | b'\n') => at_u32,
                    Block if rest.starts_with(b"*/") => at_u32,
                    OpaqueEcho if rest.starts_with(b"}}") => at_u32,
                    OpaqueLegacy if rest.starts_with(b"}}}") => at_u32,
                    OpaqueRaw if rest.starts_with(b"!!}") => at_u32,
                    Line | Block | OpaqueEcho | OpaqueLegacy | OpaqueRaw => step(at + 1),
                    Code => {
                        if rest
                            .get(..8)
                            .is_some_and(|text| text.eq_ignore_ascii_case(b"@endcode"))
                            && !rest.get(8).is_some_and(|byte| word(*byte))
                        {
                            at_u32
                        } else if let Some(quote) = quote(false) {
                            resume(after(at + 1, quote, 1))
                        } else {
                            step(comment(false).unwrap_or(at + 1))
                        }
                    }
                    Tag | AttributeSingle | AttributeDouble => {
                        if matches!(
                            (scan, byte),
                            (Tag, b'>') | (AttributeSingle, b'\'') | (AttributeDouble, b'"')
                        ) {
                            at_u32
                        } else if let Some((at, echo, width)) = echo {
                            resume(after(at, echo, width))
                        } else if matches!(scan, Tag) {
                            match byte {
                                b'<' => MISSING,
                                b'\'' => resume(after(at + 1, AttributeSingle, 1)),
                                b'"' => resume(after(at + 1, AttributeDouble, 1)),
                                b'(' => resume(after(at + 1, Paren, 1)),
                                _ => match inline_paren {
                                    Some(args) => resume(after(args + 1, Paren, 1)),
                                    None => step(at + 1),
                                },
                            }
                        } else {
                            step(at + 1)
                        }
                    }
                    Paren | Brace | Bracket | Echo | Legacy | Raw => {
                        let close: &[u8] = match scan {
                            Paren => b")",
                            Brace => b"}",
                            Bracket => b"]",
                            Echo => b"}}",
                            Legacy => b"}}}",
                            Raw => b"!!}",
                            _ => unreachable!(),
                        };
                        let php = mode == Mode::Lossless && matches!(scan, Paren);
                        if rest.starts_with(close) {
                            at_u32
                        } else if let Some(quote) = quote(php) {
                            resume(after(at + 1, quote, 1))
                        } else if let Some(end) = comment(php) {
                            step(end)
                        } else {
                            match byte {
                                b'(' => resume(after(at + 1, Paren, 1)),
                                b'{' if !php => resume(after(at + 1, Brace, 1)),
                                b'[' if !php => resume(after(at + 1, Bracket, 1)),
                                _ => step(at + 1),
                            }
                        }
                    }
                }
            });
            suffix[at - start] = row;
        }
        Self {
            start,
            suffix,
            ..Self::default()
        }
    }

    pub(super) fn echo_scan(close: &[u8], opaque: bool) -> Scan {
        match (close, opaque) {
            (b"}}", false) => Scan::Echo,
            (b"}}}", false) => Scan::Legacy,
            (b"!!}", false) => Scan::Raw,
            (b"}}", true) => Scan::OpaqueEcho,
            (b"}}}", true) => Scan::OpaqueLegacy,
            (b"!!}", true) => Scan::OpaqueRaw,
            _ => unreachable!("Blade echo delimiter"),
        }
    }
}

impl Scan {
    fn closer(self) -> Option<&'static [u8]> {
        match self {
            Self::Paren => Some(b")"),
            Self::Echo | Self::OpaqueEcho => Some(b"}}"),
            Self::Legacy | Self::OpaqueLegacy => Some(b"}}}"),
            Self::Raw | Self::OpaqueRaw => Some(b"!!}"),
            Self::Code => Some(b"@endcode"),
            Self::Tag => Some(b">"),
            _ => None,
        }
    }
}
