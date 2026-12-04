use std::fmt;

use crate::{
    ast::Expr,
    encode::{ArrayKey, JsonKind, JsonValue},
    error::{Error, ErrorKind, Result},
    value::Value,
};

use super::{Buffer, Evaluator, Loader, Renderer};

impl<L: Loader> Renderer<'_, '_, L> {
    pub(super) fn debug_directive(
        &mut self,
        abort: bool,
        args: &[Expr],
        eval: &mut Evaluator<'_>,
        out: &mut Buffer,
    ) -> Result<()> {
        let limits = self.budget.limits();
        let values = eval.expansion_limit();
        let mut dump = Dump {
            text: String::new(),
            bytes: self.budget.remaining_output(),
            values,
        };
        for (index, arg) in args.iter().enumerate() {
            if index != 0 {
                dump.push("\n")?;
            }
            dump.value(&eval.eval(arg)?, limits.depth.min(128))?;
        }
        eval.charge_expansion(values - dump.values)?;
        if abort {
            return Err(Error::new(
                ErrorKind::DebugAbort,
                format!("@dd stopped rendering\n{}", dump.text),
                None,
            ));
        }
        if !self.env.plain_text {
            self.write(out, "<pre class=\"oxblade-dump\">")?;
        }
        Value::string(dump.text).write_text((!self.env.plain_text).then_some(true), |part| {
            self.write(out, part)
        })?;
        if !self.env.plain_text {
            self.write(out, "</pre>")?;
        }
        Ok(())
    }
}

struct Dump {
    text: String,
    bytes: usize,
    values: usize,
}

impl Dump {
    fn push(&mut self, part: &str) -> Result<()> {
        fmt::Write::write_str(self, part).map_err(|_| limit())
    }

    fn formatted(&mut self, args: fmt::Arguments<'_>) -> Result<()> {
        fmt::write(self, args).map_err(|_| limit())
    }

    fn value(&mut self, value: &dyn JsonValue, depth: usize) -> Result<()> {
        self.values = self.values.checked_sub(1).ok_or_else(limit)?;
        match value.json_kind() {
            JsonKind::Null => self.push("None"),
            JsonKind::Bool(value) => self.formatted(format_args!("{value}")),
            JsonKind::Integer(value) => self.formatted(format_args!("{value}")),
            JsonKind::Unsigned(value) => self.formatted(format_args!("{value}")),
            JsonKind::Float(value) => self.formatted(format_args!("{value:?}")),
            JsonKind::String(value) => self.quoted(value),
            JsonKind::Array(entries) | JsonKind::Object(entries) => {
                let depth = depth.checked_sub(1).ok_or_else(limit)?;
                self.push("{")?;
                for (index, (key, value)) in entries.enumerate() {
                    if index != 0 {
                        self.push(", ")?;
                    }
                    match key {
                        ArrayKey::Integer(key) => self.formatted(format_args!("{key}"))?,
                        ArrayKey::String(key) => self.quoted(key)?,
                    }
                    self.push(": ")?;
                    self.value(value, depth)?;
                }
                self.push("}")
            }
        }
    }

    fn quoted(&mut self, bytes: &[u8]) -> Result<()> {
        match std::str::from_utf8(bytes) {
            Ok(text) => self.formatted(format_args!("{text:?}")),
            Err(_) => self.push("<invalid UTF-8>"),
        }
    }
}

impl fmt::Write for Dump {
    fn write_str(&mut self, part: &str) -> fmt::Result {
        self.bytes = self.bytes.checked_sub(part.len()).ok_or(fmt::Error)?;
        self.text.push_str(part);
        Ok(())
    }
}

fn limit() -> Error {
    Error::new(ErrorKind::Limit, "debug dump limit exceeded", None)
}
