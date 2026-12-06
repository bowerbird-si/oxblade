use crate::{error::Result, library::CallLimits};

// Syntax adapted from laravel-rust-format-core's MIT-licensed Str::isJson.
// The upstream recognizer is not exposed as a stream. Keep its
// syntax-only semantics (no numeric conversion, 511 containers and paired
// surrogate escapes) while accounting for bytes consumed before each step.
pub(super) fn validate(text: &str, limits: CallLimits<'_>) -> Result<bool> {
    if limits.work.is_none() {
        return Ok(laravel_rust_format_core::str::is_json(text));
    }
    let mut scan = Scan {
        bytes: text.as_bytes(),
        limits,
    };
    scan.document()
}

pub(super) fn quoted_token<'s>(text: &'s str, limits: CallLimits<'_>) -> Result<Option<&'s str>> {
    let mut scan = Scan {
        bytes: text.as_bytes(),
        limits,
    };
    if scan.string()? {
        Ok(text.get(..text.len() - scan.bytes.len()))
    } else {
        Ok(None)
    }
}

#[derive(Clone, Copy)]
enum Frame {
    ArrayFirst,
    ArrayValue,
    ArrayAfter,
    ObjectFirst,
    ObjectKey,
    ObjectAfter,
}

struct Scan<'s, 'b> {
    bytes: &'s [u8],
    limits: CallLimits<'b>,
}

impl Scan<'_, '_> {
    fn peek(&self) -> Result<Option<u8>> {
        if let Some(&byte) = self.bytes.first() {
            self.limits.charge_work(1)?;
            Ok(Some(byte))
        } else {
            Ok(None)
        }
    }

    fn next(&mut self) -> Result<Option<u8>> {
        let byte = self.peek()?;
        if byte.is_some() {
            self.bytes = &self.bytes[1..];
        }
        Ok(byte)
    }

    fn eat(&mut self, byte: u8) -> Result<bool> {
        if self.peek()? == Some(byte) {
            self.bytes = &self.bytes[1..];
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn skip(&mut self, accepts: impl Fn(u8) -> bool) -> Result<bool> {
        let before = self.bytes.len();
        while self.peek()?.is_some_and(&accepts) {
            self.bytes = &self.bytes[1..];
        }
        Ok(self.bytes.len() < before)
    }

    fn whitespace(&mut self) -> Result<()> {
        self.skip(|byte| matches!(byte, b' ' | b'\r' | b'\n' | b'\t'))?;
        Ok(())
    }

    fn literal(&mut self, literal: &[u8]) -> Result<bool> {
        for &byte in literal {
            if !self.eat(byte)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn document(&mut self) -> Result<bool> {
        use Frame::*;

        // An explicit stack keeps the legacy JSON nesting ceiling independent
        // of the size of the Rust thread stack.
        let mut frames = Vec::new();
        if !self.value(&mut frames)? {
            return Ok(false);
        }
        while let Some(frame) = frames.last().copied() {
            self.whitespace()?;
            let next = match frame {
                ArrayFirst if self.eat(b']')? => {
                    frames.pop();
                    continue;
                }
                ObjectFirst if self.eat(b'}')? => {
                    frames.pop();
                    continue;
                }
                ArrayFirst | ArrayValue => ArrayAfter,
                ObjectFirst | ObjectKey => {
                    if !self.string()? {
                        return Ok(false);
                    }
                    self.whitespace()?;
                    if !self.eat(b':')? {
                        return Ok(false);
                    }
                    ObjectAfter
                }
                ArrayAfter | ObjectAfter => {
                    let array = matches!(frame, ArrayAfter);
                    let close = if array { b']' } else { b'}' };
                    if self.eat(close)? {
                        frames.pop();
                    } else if self.eat(b',')? {
                        let top = frames.len() - 1;
                        frames[top] = if array { ArrayValue } else { ObjectKey };
                    } else {
                        return Ok(false);
                    }
                    continue;
                }
            };
            let top = frames.len() - 1;
            frames[top] = next;
            if !self.value(&mut frames)? {
                return Ok(false);
            }
        }
        self.whitespace()?;
        Ok(self.bytes.is_empty())
    }

    fn value(&mut self, frames: &mut Vec<Frame>) -> Result<bool> {
        self.whitespace()?;
        match self.peek()? {
            Some(byte @ (b'{' | b'[')) if frames.len() < 511 => {
                self.next()?;
                self.limits.charge_work(1)?;
                frames.push(if byte == b'{' {
                    Frame::ObjectFirst
                } else {
                    Frame::ArrayFirst
                });
                Ok(true)
            }
            Some(b'"') => self.string(),
            Some(b't') => self.literal(b"true"),
            Some(b'f') => self.literal(b"false"),
            Some(b'n') => self.literal(b"null"),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Ok(false),
        }
    }

    fn string(&mut self) -> Result<bool> {
        if !self.eat(b'"')? {
            return Ok(false);
        }
        loop {
            match self.next()? {
                Some(b'"') => return Ok(true),
                Some(b'\\') => match self.next()? {
                    Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {}
                    Some(b'u') => match self.hex()? {
                        Some(0xd800..=0xdbff) => {
                            if !self.literal(b"\\u")?
                                || !matches!(self.hex()?, Some(0xdc00..=0xdfff))
                            {
                                return Ok(false);
                            }
                        }
                        None | Some(0xdc00..=0xdfff) => return Ok(false),
                        _ => {}
                    },
                    _ => return Ok(false),
                },
                Some(0..=0x1f) | None => return Ok(false),
                _ => {}
            }
        }
    }

    fn hex(&mut self) -> Result<Option<u16>> {
        let mut value = 0;
        for _ in 0..4 {
            let Some(digit) = self.next()?.and_then(|byte| char::from(byte).to_digit(16)) else {
                return Ok(None);
            };
            value = (value << 4) | digit as u16;
        }
        Ok(Some(value))
    }

    fn number(&mut self) -> Result<bool> {
        self.eat(b'-')?;
        let digit = |byte: u8| byte.is_ascii_digit();
        if !self.eat(b'0')? && !self.skip(digit)? {
            return Ok(false);
        }
        if self.eat(b'.')? && !self.skip(digit)? {
            return Ok(false);
        }
        if self.eat(b'e')? || self.eat(b'E')? {
            if !self.eat(b'+')? {
                self.eat(b'-')?;
            }
            return self.skip(digit);
        }
        Ok(true)
    }
}
