use super::{php_values::PhpView, render_error};
use crate::{error::Result, library::CallLimits};
use laravel_rust_format_core::php::{self, AsPhpValue, PhpKind};

/// Match the upstream parameter grammar to bound each conversion before invoking
/// it. Forward the flags and specifier verbatim and use sequential parameters in
/// the forwarded conversion. The upstream formatter still owns conversion.
pub(super) fn bounded(
    format: &str,
    args: &[PhpView<'_>],
    limits: CallLimits<'_>,
) -> Result<Vec<u8>> {
    limits.charge_work(format.len())?;
    let mut parser = Format {
        rest: format.as_bytes(),
        args,
        next: 0,
    };
    let mut output = Vec::new();
    let mut conversion = Vec::new();
    while let Some(percent) = parser.rest.iter().position(|&byte| byte == b'%') {
        limits.check_bytes(output.len().checked_add(percent))?;
        output.extend_from_slice(&parser.rest[..percent]);
        parser.rest = &parser.rest[percent + 1..];
        if parser.take(b'%') {
            limits.check_bytes(output.len().checked_add(1))?;
            output.push(b'%');
            continue;
        }

        let position = parser.position()?;
        let flags = parser.flags()?;
        conversion.clear();
        conversion.push(b'%');
        conversion.extend_from_slice(flags);
        let mut parameters = [None; 3];
        let mut count = 0;
        let width = parser.measure(&mut conversion, &mut parameters, &mut count)?;
        let precision = if parser.take(b'.') {
            conversion.push(b'.');
            parser.measure(&mut conversion, &mut parameters, &mut count)?
        } else {
            None
        };
        if parser.take(b'l') {
            conversion.push(b'l');
        }
        let (&specifier, rest) = parser.rest.split_first().ok_or_else(invalid_format)?;
        parser.rest = rest;
        conversion.push(specifier);
        let argument = parser.argument(position)?;
        parameters[count] = Some(argument);

        for measure in [width, precision].into_iter().flatten() {
            if measure >= 0 {
                limits.check_bytes(usize::try_from(measure).ok())?;
            }
        }
        let width = width.unwrap_or_default().max(0) as usize;
        let text_bytes = match (specifier, argument.kind()) {
            (b's', PhpKind::String(text)) => precision
                .filter(|&n| n >= 0)
                .map_or(text.len(), |n| text.len().min(n as usize)),
            _ => 0,
        };
        limits.check_bytes(output.len().checked_add(width.max(text_bytes)))?;
        let spec = std::str::from_utf8(&conversion).map_err(|_| invalid_format())?;
        // Every initialized parameter is referenced exactly once by the
        // normalized conversion.
        let mut sequential = [argument; 3];
        for (slot, parameter) in sequential.iter_mut().zip(parameters.into_iter().flatten()) {
            *slot = parameter;
        }
        let float = matches!(
            specifier,
            b'e' | b'E' | b'f' | b'F' | b'g' | b'G' | b'h' | b'H'
        );
        let mut converted = None;
        if float {
            super::php_values::charge_numeric_cast(argument, limits)?;
            converted = Some(PhpView::Scalar(PhpKind::Float(php::floatval(argument))));
            if let Some(value) = &converted {
                sequential[count] = value;
            }
        }
        let minimum = match specifier {
            b's' | b'd' | b'u' | b'b' | b'o' | b'x' | b'X' => width.max(text_bytes),
            // Non-finite values do not pad. Characters and literal percents
            // also ignore width.
            _ if matches!(&converted, Some(PhpView::Scalar(PhpKind::Float(value))) if value.is_finite()) => {
                width
            }
            _ => 0,
        };
        limits.charge_work(minimum)?;
        if matches!(specifier, b'c' | b'd' | b'u')
            || precision.is_none() && matches!(specifier, b'b' | b'o' | b'x' | b'X')
        {
            super::php_values::charge_numeric_cast(argument, limits)?;
        }
        let bytes = php::sprintf_bytes(spec, &sequential[..count + 1])
            .map_err(|error| render_error(error.to_string()))?;
        limits.check_bytes(output.len().checked_add(bytes.len()))?;
        limits.charge_work(bytes.len().saturating_sub(minimum))?;
        output.extend_from_slice(&bytes);
    }
    limits.check_bytes(output.len().checked_add(parser.rest.len()))?;
    output.extend_from_slice(parser.rest);
    Ok(output)
}

struct Format<'a, 's> {
    rest: &'a [u8],
    args: &'a [PhpView<'s>],
    next: usize,
}

impl<'a, 's> Format<'a, 's> {
    fn take(&mut self, byte: u8) -> bool {
        if let Some(rest) = self.rest.strip_prefix(&[byte]) {
            self.rest = rest;
            true
        } else {
            false
        }
    }

    fn digits(&self) -> usize {
        self.rest
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
    }

    fn position(&mut self) -> Result<Option<usize>> {
        let digits = self.digits();
        if digits == 0 || self.rest.get(digits) != Some(&b'$') {
            return Ok(None);
        }
        let number = number(&self.rest[..digits])?;
        if !(1..i32::MAX).contains(&number) {
            return Err(invalid_format());
        }
        self.rest = &self.rest[digits + 1..];
        Ok(Some(number as usize - 1))
    }

    fn argument(&mut self, position: Option<usize>) -> Result<&'a PhpView<'s>> {
        let index = position.unwrap_or_else(|| {
            let index = self.next;
            self.next += 1;
            index
        });
        self.args
            .get(index)
            .ok_or_else(|| render_error(format!("missing PHP sprintf argument {}", index + 1)))
    }

    fn flags(&mut self) -> Result<&'a [u8]> {
        let mut end = 0;
        while let Some(flag) = self.rest.get(end) {
            match flag {
                b'-' | b'+' | b'0' | b' ' => end += 1,
                b'\'' if end + 1 < self.rest.len() => end += 2,
                b'\'' => return Err(invalid_format()),
                _ => break,
            }
        }
        let (flags, rest) = self.rest.split_at(end);
        self.rest = rest;
        Ok(flags)
    }

    fn measure(
        &mut self,
        conversion: &mut Vec<u8>,
        parameters: &mut [Option<&'a PhpView<'s>>; 3],
        count: &mut usize,
    ) -> Result<Option<i64>> {
        if self.take(b'*') {
            conversion.push(b'*');
            let position = self.position()?;
            let parameter = self.argument(position)?;
            let PhpKind::Int(value) = parameter.kind() else {
                return Err(render_error(
                    "PHP sprintf width and precision must be integers",
                ));
            };
            parameters[*count] = Some(parameter);
            *count += 1;
            return Ok(Some(value));
        }
        let digits = self.digits();
        if digits == 0 {
            return Ok(None);
        }
        let (digits, rest) = self.rest.split_at(digits);
        self.rest = rest;
        conversion.extend_from_slice(digits);
        Ok(Some(i64::from(number(digits)?)))
    }
}

fn number(bytes: &[u8]) -> Result<i32> {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|digits| digits.parse().ok())
        .ok_or_else(invalid_format)
}

fn invalid_format() -> crate::error::Error {
    render_error("invalid PHP sprintf conversion")
}
