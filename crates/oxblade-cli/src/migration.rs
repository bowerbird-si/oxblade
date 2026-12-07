//! Join the lossless Blade reader with PHP CST translation and reporting.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

use mago_span::HasSpan;
use mago_syntax::cst::*;

use crate::{
    analysis::{CallSite, Fragment},
    calls::{fallback_expr, join, translation_arguments},
    flow::{BladeJumps, Control, Jump, Scope},
    php::{
        BindingWidening, Config, Extensions, INCLUDE_DATA_DYNAMIC, Issue, Result, Translator, Ty,
        UNSUPPORTED, Value, closure_arity, direct, has_offset_receiver, identifier, literal_string,
        name, parse, ungroup,
    },
    reader::{self, Kind, Token},
    renames::DirectiveRename,
    report::{FileReport, Todo, Warning},
    statements::LoopBody,
};

pub(crate) fn migrate(
    source: &str,
    path: &str,
    config: &Config,
) -> (String, FileReport, Vec<CallSite>) {
    let object_bearing = crate::object_sources::object_bearing(source, config);
    let widening = std::rc::Rc::new(std::cell::RefCell::new(BindingWidening::default()));
    loop {
        let before = widening.borrow().revision;
        let result = migrate_pass(source, path, config, object_bearing, widening.clone());
        if widening.borrow().revision == before {
            return result;
        }
    }
}

fn migrate_pass(
    source: &str,
    path: &str,
    config: &Config,
    object_bearing: bool,
    widening: std::rc::Rc<std::cell::RefCell<BindingWidening>>,
) -> (String, FileReport, Vec<CallSite>) {
    let mut migration = Migration {
        source,
        line_starts: source
            .match_indices('\n')
            .map(|(index, _)| index + 1)
            .collect(),
        translator: Translator::new(config, object_bearing),
        report: FileReport {
            file: path.into(),
            object_fallback: object_bearing,
            ..FileReport::default()
        },
        scopes: Vec::new(),
        case_operands: BTreeMap::new(),
    };
    migration.translator.mutable = mutable_bindings(source);
    migration.translator.widening = widening;
    let hoisted = {
        let facts = migration.translator.widening.borrow();
        facts
            .hoisted
            .difference(&facts.legacy_escapes)
            .cloned()
            .collect::<Vec<_>>()
    };
    let mut output = String::new();
    for var in hoisted {
        let slot = Translator::local_slot(&var);
        output.push_str(&format!("@let(mut {slot}: Any = [])"));
        migration.translator.unset.insert(var.clone());
        migration.translator.declared.insert(var.clone());
        migration.translator.mutable_locals.insert(var);
    }
    output.push_str(&migration.fragment(source, 0, true));
    // A previous TODO may have replaced a structural token. Diagnose a
    // missing closer only after the remaining migration is clean.
    if migration.report.pending == 0
        && let Some(scope) = migration
            .scopes
            .iter()
            .rev()
            .find(|scope| scope.conditional)
    {
        let start = scope.start;
        let original = &source[start..scope.end];
        let issue = Issue(
            "blade-block",
            "close the Blade conditional or escape the opening @ if it is literal text",
        );
        migration.issue(start, original, &issue);
        output.push_str(&marker(original, &issue));
    }
    let mut findings = std::mem::take(&mut migration.translator.findings);
    let calls = std::mem::take(&mut findings.calls);
    migration.report.skeleton = findings.skeleton(path, &migration.report.todos, config);
    (output, migration.report, calls)
}

struct Migration<'a> {
    source: &'a str,
    line_starts: Vec<usize>,
    translator: Translator<'a>,
    report: FileReport,
    scopes: Vec<TemplateScope>,
    case_operands: BTreeMap<usize, String>,
}

struct TemplateScope {
    closer: String,
    rendered_closer: Option<&'static str>,
    conditional: bool,
    exits: Vec<Scope>,
    exhaustive: bool,
    state: Scope,
    start: usize,
    end: usize,
}

impl Migration<'_> {
    fn line(&self, offset: usize) -> usize {
        self.line_starts.partition_point(|start| *start <= offset) + 1
    }

    fn issue(&mut self, offset: usize, original: &str, issue: &Issue) {
        self.report.todos.push(Todo {
            file: self.report.file.clone(),
            line: self.line(offset),
            kind: issue.0.into(),
            message: issue.1.into(),
            original: original.into(),
        });
        *self.report.by_kind.entry(issue.0.into()).or_default() += 1;
        self.report.pending += 1;
    }

    fn warnings(&mut self, offset: usize) {
        let line = self.line(offset);
        self.report.warnings.extend(
            std::mem::take(&mut self.translator.warnings)
                .into_iter()
                .map(|message| Warning { line, message }),
        );
    }

    fn fragment(&mut self, source: &str, offset: usize, rename_extensions: bool) -> String {
        let mut out = String::new();
        let tokens = if rename_extensions {
            reader::read_with_renames(source, &self.translator.config.extensions.rename)
        } else {
            reader::read(source)
        };
        let mut i = 0;
        while let Some(token) = tokens.get(i) {
            let position = offset + token.start;
            if matches!(token.kind, Kind::Directive { name, args: Some(_) } if name.eq_ignore_ascii_case("switch"))
            {
                if let Some((end, opening)) = self.switch(&tokens, i, offset) {
                    out.push_str(&opening);
                    i = end;
                } else {
                    out.push_str(token.raw);
                }
            } else {
                out.push_str(&self.token(
                    token,
                    position,
                    loop_body(source, &tokens, i),
                    rename_extensions,
                ));
            }
            self.warnings(position);
            i += 1;
        }
        out
    }

    fn token(
        &mut self,
        token: &Token<'_>,
        offset: usize,
        loop_body: Option<&str>,
        rename_extensions: bool,
    ) -> String {
        let raw = token.raw;
        let result = match &token.kind {
            Kind::Text | Kind::Comment | Kind::Verbatim => return raw.into(),
            Kind::Component { attributes } | Kind::Slot { attributes, .. } => {
                return self.tag(
                    raw,
                    *attributes,
                    matches!(token.kind, Kind::Slot { .. }),
                    offset,
                    rename_extensions,
                );
            }
            Kind::RawPhp => {
                let line = self.line(offset);
                let source = format!(
                    "<?php
?>{raw}"
                );
                let _ = parse(&source, |statements| {
                    Fragment {
                        source: &source,
                        line,
                        directive: "",
                    }
                    .scan(
                        statements,
                        &self.translator.model_locals(),
                        &mut self.translator.findings,
                    );
                    Ok(())
                });
                Err(Issue(
                    "php-raw",
                    "replace this PHP tag with an oxblade expression or move it to the view model. Templates cannot execute PHP",
                ))
            }
            Kind::Incomplete => Err(Issue(
                "php-raw",
                "close the Blade construct before retrying migration. The reader cannot identify the PHP fragment boundary",
            )),
            Kind::Php(body) => return self.php_block(raw, body, offset),
            Kind::Echo {
                body,
                raw: raw_echo,
            } => {
                let arg = &raw[body.clone()];
                self.translator.line = self.line(offset + body.start);
                let expression = expression(&mut self.translator, arg, |t, e| t.expr(e));
                expression.and_then(|value| {
                    if *raw_echo && value.echoes_collection() {
                        return Err(Issue(
                            "collection-echo",
                            "choose explicit JSON encoding and its HTML trust in the view model. Raw PHP collection output can bypass escaping",
                        ));
                    }
                    if matches!(value.ty, Ty::List | Ty::Map) && !value.echoes_collection() {
                        return Err(Issue(
                            "array-echo",
                            "choose explicit text or JSON encoding. A PHP array is not a printable Blade value",
                        ));
                    }
                    let is_map = value.code.starts_with('{');
                    let code = if *raw_echo {
                        if !matches!(value.ty, Ty::Html | Ty::Attributes) {
                            self.translator
                                .warn("Verify that this raw echo receives trusted HTML.");
                        }
                        value.code
                    } else {
                        value.echo()
                    };
                    self.translator.check_php_calls(&code)?;
                    let replacement = preserve_padding(arg, &code);
                    Ok(replace(
                        raw,
                        body.clone(),
                        &if is_map && replacement.starts_with('{') {
                            format!(" {replacement} ")
                        } else {
                            replacement
                        },
                    ))
                })
            }
            Kind::Directive { name, args } => {
                if rename_extensions
                    && let Some(rename) = self
                        .translator
                        .config
                        .extensions
                        .rename
                        .directives
                        .get(*name)
                    && (args.is_some()
                        || !self.source[offset + raw.len()..]
                            .trim_start_matches([' ', '\t'])
                            .starts_with(['=', '.', '-', ':']))
                {
                    return self.rename_directive(raw, name, args.as_ref(), rename, offset);
                }
                let lower = name.to_ascii_lowercase();
                let extension = extension_directive(&self.translator.config.extensions, name);
                if let Some(extension) = extension {
                    match extension {
                        ExtensionDirective::Open(condition) => self.scopes.push(TemplateScope {
                            closer: format!("end{condition}"),
                            rendered_closer: None,
                            conditional: true,
                            exits: Vec::new(),
                            exhaustive: false,
                            state: self.translator.scope(),
                            start: offset,
                            end: offset + raw.len(),
                        }),
                        ExtensionDirective::Branch(condition) => {
                            if let Some(scope) = self.scopes.last()
                                && scope.closer.strip_prefix("end") == Some(condition)
                            {
                                self.scope_boundary("elseif");
                            }
                        }
                        ExtensionDirective::Close => {
                            self.scope_boundary(name);
                            // Laravel's condition closer discards its operands.
                            if let Some(args) = args {
                                self.report.converted += 1;
                                return raw[..args.start - 1].trim_end().into();
                            }
                            return raw.into();
                        }
                        ExtensionDirective::Closure(open) => self.scopes.push(TemplateScope {
                            closer: format!("end{open}"),
                            rendered_closer: None,
                            conditional: false,
                            exits: Vec::new(),
                            exhaustive: false,
                            state: self.translator.scope(),
                            start: offset,
                            end: offset + raw.len(),
                        }),
                        ExtensionDirective::Inline | ExtensionDirective::IncludeAlias => {}
                    }
                } else if !reader::laravel_directive(&lower) {
                    if args.as_ref().is_some_and(|args| {
                        let args = &raw[args.clone()];
                        args.contains("{{") || args.contains("{!!")
                    }) {
                        self.issue(
                            offset,
                            raw,
                            &Issue(
                                "blade-directive",
                                "review this unregistered directive or migrate the Blade echo within its arguments manually",
                            ),
                        );
                    }
                    // The bare Laravel compiler leaves these alone, but the
                    // target grammar recognizes them as code directives.
                    if matches!(lower.as_str(), "let" | "code" | "endcode") {
                        return format!("@{raw}");
                    }
                    return raw.into();
                }
                if let Some(args) = args {
                    if self.translator.wp72() && extension.is_none() && lower == "endfor" {
                        if self.scope_boundary(&lower).as_deref() == Some("endwhile") {
                            self.report.converted += 1;
                            // Laravel's closer discards its operands.
                            return "@endwhile".into();
                        }
                        return raw.into();
                    }
                    if extension.is_none() && name.eq_ignore_ascii_case("php") {
                        return self.php_block(raw, &raw[args.clone()], offset);
                    }
                    if extension.is_none() && lower == "case" {
                        self.scope_boundary(&lower);
                        if let Some(code) = self.case_operands.remove(&offset) {
                            self.report.converted += 1;
                            return replace(raw, args.clone(), &code);
                        }
                    }
                    if extension.is_none()
                        && (lower == "elseif" || guarded_branch(&lower).is_some())
                    {
                        self.scope_boundary(&lower);
                    }
                    let previous = self.translator.scope();
                    if lower == "while" {
                        self.translator.widen_loop_types(offset);
                    }
                    self.translator.line = self.line(offset + args.start);
                    let result = directive_with_body(
                        &mut self.translator,
                        if extension.is_some() { name } else { &lower },
                        &raw[args.clone()],
                        loop_body,
                        extension,
                        offset,
                    );
                    let header = std::mem::take(&mut self.translator.loop_header);
                    let initialized = header.for_init.as_ref().map(|_| self.translator.scope());
                    if matches!(lower.as_str(), "for" | "foreach" | "forelse") {
                        self.translator.widen_loop_types(offset);
                    }
                    if extension.is_none() && lower == "error" {
                        self.translator.declared.insert("message".into());
                        self.translator.mutable_locals.remove("message");
                        self.translator.literal_strings.remove("message");
                    }
                    if extension.is_none()
                        && let Some(closer) = scope_closer(&lower)
                    {
                        if loop_closer(closer) {
                            self.translator.controls.push(Control {
                                offset,
                                fresh: header.fresh.clone(),
                                for_counter: header.for_counter.clone(),
                                entry_shapes: previous.write_shapes.clone(),
                                nonempty: header.nonempty,
                                ..Control::default()
                            });
                            self.translator.reachable &= header.nonempty != Some(false);
                        }
                        let mut entry = initialized.unwrap_or(previous);
                        if self.translator.wp72()
                            && lower == "if"
                            && result.is_ok()
                            && raw[args.clone()].trim().eq_ignore_ascii_case("true")
                        {
                            // The fallthrough cannot retain a caller binding.
                            entry.reachable = false;
                        }
                        self.scopes.push(TemplateScope {
                            closer: closer.into(),
                            rendered_closer: header.for_init.as_ref().map(|_| "endwhile"),
                            conditional: !loop_closer(closer),
                            exits: Vec::new(),
                            exhaustive: false,
                            state: entry,
                            start: offset,
                            end: offset + raw.len(),
                        });
                    }
                    if result.is_ok()
                        && let Some(ExtensionDirective::Closure(_)) = extension
                        && let Some(scope) = self.scopes.last_mut()
                    {
                        // The target stays callable after the block; the body's own
                        // variables do not.
                        scope.state = self.translator.scope();
                    }
                    result.and_then(|code| {
                        self.translator.check_php_calls(&code)?;
                        if let Some(jump) = blade_jump(&lower) {
                            let depth = code.parse::<usize>().ok();
                            self.translator
                                .jump(jump, depth.unwrap_or(1), depth.is_none());
                        }
                        let mut opening = replace(
                            raw,
                            args.clone(),
                            &preserve_padding(&raw[args.clone()], &code),
                        );
                        if let Some(init) = &header.for_init {
                            self.translator.check_php_calls(init)?;
                            opening.replace_range(1..1 + name.len(), "while");
                            opening = format!("@code {init} @endcode") + "{{-- --}}" + &opening;
                        }
                        if !header.assignments().is_empty() {
                            opening.push_str("@code ");
                            opening.push_str(&header.assignments().join(" "));
                            opening.push_str(" @endcode{{-- --}}");
                        }
                        Ok(opening)
                    })
                } else {
                    if extension.is_some() {
                        return raw.into();
                    }
                    if let Some(jump) = blade_jump(&lower) {
                        self.translator.jump(jump, 1, false);
                    }
                    let closer = self.scope_boundary(&lower);
                    if let Some(closer) = closer
                        && closer != lower
                    {
                        self.report.converted += 1;
                        return if self.translator.wp72() {
                            replace(raw, 1..1 + name.len(), &closer)
                        } else {
                            format!("@{closer}")
                        };
                    }
                    if matches!(lower.as_str(), "auth" | "guest" | "production" | "once")
                        && let Some(closer) = scope_closer(&lower)
                    {
                        self.scopes.push(TemplateScope {
                            closer: closer.into(),
                            rendered_closer: None,
                            conditional: true,
                            exits: Vec::new(),
                            exhaustive: false,
                            state: self.translator.scope(),
                            start: offset,
                            end: offset + raw.len(),
                        });
                    }
                    return raw.into();
                }
            }
        };
        match result {
            Ok(code) => {
                self.report.converted += 1;
                code
            }
            Err(issue) => {
                self.issue(offset, raw, &issue);
                match &token.kind {
                    Kind::Echo { body, .. } => replace(
                        raw,
                        body.clone(),
                        &format!(" {} ", fallback_expr(&raw[body.clone()], &issue, '\'')),
                    ),
                    Kind::Directive {
                        name,
                        args: Some(args),
                    } => {
                        let fallback = fallback_expr(raw, &issue, '\'');
                        let lower = name.to_ascii_lowercase();
                        if matches!(
                            lower.as_str(),
                            "props"
                                | "aware"
                                | "use"
                                | "inject"
                                | "unset"
                                | "include"
                                | "includeif"
                                | "includewhen"
                                | "includeunless"
                                | "includefirst"
                                | "includeisolated"
                                | "extends"
                                | "extendsfirst"
                                | "each"
                        ) || matches!(
                            extension_directive(&self.translator.config.extensions, name),
                            Some(ExtensionDirective::IncludeAlias)
                        ) {
                            return marker(raw, &issue);
                        }
                        let expr = match lower.as_str() {
                            "foreach" | "forelse" | "for" => {
                                format!("_migration_item in {fallback}")
                            }
                            _ => fallback,
                        };
                        replace(raw, args.clone(), &expr)
                    }
                    _ => marker(raw, &issue),
                }
            }
        }
    }

    fn rename_directive(
        &mut self,
        raw: &str,
        name: &str,
        args: Option<&Range<usize>>,
        rename: &DirectiveRename,
        offset: usize,
    ) -> String {
        let mut output = format!("@{}", rename.to);
        let name_end = 1 + name.len();
        if let (Some(args), Some(translation)) = (args, &rename.arguments) {
            self.translator.line = self.line(offset + args.start);
            let original = &raw[args.clone()];
            let result =
                with_directive_arguments(&mut self.translator, name, original, |t, args| {
                    Ok(join(&t.arguments_with_maps(args, Some(&translation.maps))?))
                })
                .and_then(|code| {
                    self.translator.check_php_calls(&code)?;
                    Ok(code)
                });
            match result {
                Ok(code) => {
                    output.push_str(&raw[name_end..args.start]);
                    output.push_str(&preserve_padding(original, &code));
                    output.push_str(&raw[args.end..]);
                }
                Err(issue) => {
                    self.issue(offset, raw, &issue);
                    return marker(raw, &issue);
                }
            }
        } else {
            output.push_str(&raw[name_end..]);
        }
        self.report.converted += 1;
        output
    }

    fn tag(
        &mut self,
        raw: &str,
        attributes: usize,
        slot: bool,
        offset: usize,
        rename_extensions: bool,
    ) -> String {
        let mut output = raw[..attributes].to_owned();
        if rename_extensions {
            let from = if raw.starts_with("</") { 2 } else { 1 };
            if let Some((namespace, local)) = raw[from..attributes].split_once(':')
                && let Some(to) = self
                    .translator
                    .config
                    .extensions
                    .rename
                    .tag_namespaces
                    .get(namespace)
            {
                output = format!("{}{to}:{local}", &raw[..from]);
                self.report.converted += 1;
            }
        }
        if slot && let Some((prefix, slot_name)) = output.split_once("x-slot:") {
            output = format!("{prefix}x-slot:{}", name(slot_name));
        }
        let mut pos = attributes;
        while pos < raw.len() {
            let tail = &raw[pos..];
            let Some(ch) = tail.chars().next() else { break };
            if ch.is_whitespace() || ch == '>' || tail.starts_with("/>") {
                output.push(ch);
                pos += ch.len_utf8();
                continue;
            }
            if matches!(ch, '@' | '{')
                && let Some((len, kind)) = reader::at(tail, raw[..pos].chars().next_back())
                && match &kind {
                    Kind::Directive { name, args } => {
                        (reader::laravel_directive(name)
                            || extension_directive(&self.translator.config.extensions, name)
                                .is_some()
                            || (rename_extensions
                                && self
                                    .translator
                                    .config
                                    .extensions
                                    .rename
                                    .directives
                                    .contains_key(*name)))
                            && (args.is_some()
                                || !tail[len..].trim_start().starts_with(['=', '.', '-', ':']))
                    }
                    _ => true,
                }
            {
                let token = Token {
                    start: pos,
                    raw: &tail[..len],
                    kind,
                };
                output.push_str(&self.token(&token, offset + pos, None, rename_extensions));
                self.warnings(offset + pos);
                pos += len;
                continue;
            }
            let key_end = pos
                + tail
                    .find(|c: char| c.is_whitespace() || matches!(c, '=' | '/' | '>'))
                    .unwrap_or(tail.len());
            if key_end == pos {
                output.push(ch);
                pos += ch.len_utf8();
                continue;
            }
            let key = &raw[pos..key_end];
            if let Some(shorthand) = key.strip_prefix(":$") {
                let field = name(shorthand);
                if !self.translator.declared.contains(&field) {
                    self.translator
                        .findings
                        .read(field.clone(), Ty::Unknown, false);
                }
                output.push_str(":$");
                output.push_str(&field);
                self.report.converted += 1;
            } else {
                output.push_str(key);
            }
            let eq_at = key_end + raw[key_end..].len() - raw[key_end..].trim_start().len();
            if !raw[eq_at..].starts_with('=') {
                pos = key_end;
                continue;
            }
            let val_at = eq_at + 1 + raw[eq_at + 1..].len() - raw[eq_at + 1..].trim_start().len();
            output.push_str(&raw[key_end..val_at]);
            let Some(quote) = raw[val_at..]
                .chars()
                .next()
                .filter(|ch| matches!(ch, '\'' | '"'))
            else {
                let end = val_at
                    + raw[val_at..]
                        .find(|c: char| c.is_whitespace() || c == '>')
                        .unwrap_or(raw.len() - val_at);
                output.push_str(&raw[val_at..end]);
                pos = end;
                continue;
            };
            let start = val_at + 1;
            let end = attr_end(raw, start, quote);
            let value = &raw[start..end];
            output.push(quote);
            if key.starts_with(':') && !key.starts_with("::") {
                self.translator.line = self.line(offset + start);
                let result =
                    expression(&mut self.translator, value, |t, e| t.expr(e)).and_then(|value| {
                        self.translator.check_php_calls(&value.code)?;
                        Ok(value)
                    });
                match result {
                    Ok(v) if !v.code.contains(quote) => {
                        output.push_str(&preserve_padding(value, &v.code));
                        self.report.converted += 1;
                    }
                    result => {
                        let issue = result.err().unwrap_or(Issue(
                            "php-raw",
                            "change the outer quote or move the value into the view model. The generated expression contains the attribute delimiter",
                        ));
                        let original_end = end + usize::from(end < raw.len());
                        self.issue(offset + pos, &raw[pos..original_end], &issue);
                        let inner_quote = if quote == '"' { '\'' } else { '"' };
                        output.push_str(&fallback_expr_in_attribute(
                            value,
                            &issue,
                            quote,
                            inner_quote,
                        ));
                    }
                }
            } else if slot && key == "name" && identifier(value) {
                output.push_str(&name(value));
            } else {
                // Attribute values keep their existing Blade echo handling.
                // Do not apply extension renames to quoted markup or client code.
                output.push_str(&self.fragment(value, offset + start, false));
            }
            if end < raw.len() {
                output.push(quote);
                pos = end + 1;
            } else {
                pos = end;
            }
            self.warnings(offset + start);
        }
        output
    }

    fn scope_boundary(&mut self, name: &str) -> Option<String> {
        let scope = self.scopes.last_mut()?;
        let closes =
            scope.closer == name || conditional_closer(name) && conditional_closer(&scope.closer);
        let edge = self.translator.scope().edge();
        match name {
            name if (matches!(name, "elseif" | "else") && scope.conditional)
                || guarded_branch(name) == Some(scope.closer.as_str()) =>
            {
                scope.exits.extend(edge);
                scope.exhaustive |= name == "else";
                self.translator.restore(scope.state.clone());
            }
            "case" | "default" if scope.closer == "endswitch" => {
                // A case can be entered directly or by falling through.
                let mut entries = Vec::new();
                entries.extend(scope.state.edge());
                entries.extend(edge);
                scope.exhaustive |= name == "default";
                self.translator.restore(scope.state.clone());
                self.translator.join_paths(&entries, true);
            }
            "empty" if scope.closer == "endforelse" => {
                // The empty arm is entered before any iteration and is not
                // itself inside the loop's break/continue target.
                let control = self.translator.controls.pop()?;
                let nonempty = control.nonempty;
                scope.exits = self
                    .translator
                    .loop_exits(&scope.state, control, edge, false);
                scope.exhaustive = true;
                self.translator.restore(scope.state.clone());
                self.translator.reachable &= nonempty != Some(true);
            }
            _ if closes => {
                let mut scope = self.scopes.pop()?;
                self.translator.restore(scope.state.clone());
                if loop_closer(&scope.closer) && !scope.exhaustive {
                    let control = self.translator.controls.pop()?;
                    scope.exits = self
                        .translator
                        .loop_exits(&scope.state, control, edge, true);
                } else {
                    if scope.closer == "endswitch" {
                        let mut control = self.translator.controls.pop()?;
                        scope.exits.append(&mut control.breaks);
                    }
                    scope.exits.extend(edge);
                    if !scope.exhaustive {
                        scope.exits.extend(scope.state.edge());
                    }
                }
                self.translator.join_paths(&scope.exits, true);
                return Some(scope.rendered_closer.map_or(scope.closer, str::to_owned));
            }
            _ => {}
        }
        None
    }

    fn php_block(&mut self, original: &str, body: &str, offset: usize) -> String {
        let wrapped = format!("<?php\n{body}\n?>");
        let state = self.translator.scope();
        let mut issues = Vec::new();
        let body_start = original.find(body).unwrap_or(0);
        let line = self.line(offset + body_start);
        let prefix = self.source[..offset]
            .rsplit('\n')
            .next()
            .filter(|s| s.trim().is_empty())
            .unwrap_or("");
        let result = parse(&wrapped, |statements| {
            Fragment {
                source: &wrapped,
                line,
                directive: "",
            }
            .scan(
                statements,
                &self.translator.model_locals(),
                &mut self.translator.findings,
            );
            let mut translator = Translator {
                source: &wrapped,
                origin: offset + body_start,
                ..Translator::new(self.translator.config, self.translator.object_bearing)
            };
            translator.restore(state.clone());
            translator.nested_scope = !self.scopes.is_empty();
            translator.outer_for_counters = self
                .translator
                .active_for_counters()
                .map(|(offset, name)| (offset, name.to_owned()))
                .collect();
            translator.php_entry_shapes.clone_from(&state.write_shapes);
            translator.mutable = self.translator.mutable.clone();
            translator.widening = self.translator.widening.clone();
            translator.aliases = self.translator.aliases.clone();
            let statements = statements
                .iter()
                .filter(|s| {
                    !matches!(
                        s,
                        Statement::OpeningTag(_) | Statement::ClosingTag(_) | Statement::Noop(_)
                    )
                })
                .collect::<Vec<_>>();
            let mut lines = Vec::new();
            let mut imports = String::new();
            let mut fragments = String::new();
            let mut edges = Vec::new();
            for statement in &statements {
                let translated = if let Statement::Use(import) = statement {
                    import_statements(&mut translator, &import.items).map(|paths| {
                        imports.push_str(&paths);
                        String::new()
                    })
                } else {
                    let depth = self.translator.controls.len();
                    if depth > 0 {
                        let stamp = translator.statement_offset(*statement);
                        translator.blade_jumps =
                            Some(BladeJumps::new(depth, translator.jump_flag(stamp, true)));
                    }
                    translator.statement(statement, 1).and_then(|code| {
                        self.translator.check_php_calls(&code)?;
                        Ok(code)
                    })
                };
                let bridge = translator.blade_jumps.take();
                match translated {
                    Ok(line) if !line.is_empty() => {
                        if let Some(bridge) = bridge {
                            if bridge.routes.is_empty() {
                                lines.push(format!("{}{line}", bridge.prelude));
                            } else {
                                // Code jumps cannot leave @code. Stop the
                                // statement in a one-shot loop, then transfer
                                // to the actual enclosing template target.
                                let flag = &bridge.flag;
                                let line = line.replace('\n', "\n    ");
                                lines.push(format!(
                                    "{}let mut {flag} = 0;\n    while true {{\n        {line}\n        break;\n    }}",
                                    bridge.prelude
                                ));
                                fragments.push_str(&php_code(&lines, prefix));
                                fragments.push_str("{{-- --}}");
                                lines.clear();
                                for (jump, depth) in bridge.routes {
                                    let selected = jump.selector(depth);
                                    let keyword = jump.keyword();
                                    if depth == 1 {
                                        fragments
                                            .push_str(&format!("@{keyword}({flag} == {selected})"));
                                    } else {
                                        // The directive accepts either an Int depth or a Bool
                                        // guard. Use Any at the join without coercing either.
                                        fragments.push_str(&format!(
                                            "@{keyword}(if {flag} == {selected} {{ let _oxblade_depth: Any = {depth}; _oxblade_depth }} else {{ false }})"
                                        ));
                                    }
                                }
                                edges.extend(bridge.edges);
                            }
                        } else {
                            lines.push(line);
                        }
                    }
                    Ok(_) => {}
                    Err(issue) => {
                        let start = (statement.span().start.offset as usize).saturating_sub(6);
                        issues.push((
                            start.min(body.len()),
                            body.get(
                                start
                                    ..(statement.span().end.offset as usize)
                                        .saturating_sub(6)
                                        .min(body.len()),
                            )
                            .unwrap_or(body)
                            .to_owned(),
                            issue,
                        ));
                    }
                }
            }
            self.translator.warnings.append(&mut translator.warnings);
            if !issues.is_empty() {
                return Ok(String::new());
            }
            self.translator.aliases = translator.aliases.clone();
            for (jump, depth, edge) in edges {
                self.translator.restore(edge);
                self.translator.jump(jump, depth, false);
            }
            self.translator.restore(translator.scope());
            if !fragments.is_empty() {
                if !lines.is_empty() {
                    fragments.push_str(&php_code(&lines, prefix));
                }
                return Ok(format!("{imports}{fragments}"));
            }
            let [line] = &lines[..] else {
                return Ok(format!("{imports}{}", php_code(&lines, prefix)));
            };
            if let Some(binding) = line.strip_prefix("let ").filter(|_| !line.contains('\n')) {
                Ok(format!("{imports}@let({})", binding.trim_end_matches(';')))
            } else {
                if original.starts_with("@php(") || original[..body_start].trim_end().ends_with('(')
                {
                    Ok(format!("{imports}@code({})", line.trim_end_matches(';')))
                } else {
                    Ok(format!("{imports}@code {line} @endcode"))
                }
            }
        });
        if let Err(issue) = &result {
            self.issue(offset, original, issue);
            return marker(original, issue);
        }
        if !issues.is_empty() {
            for (start, raw, issue) in &issues {
                self.issue(offset + body_start + start, raw, issue);
            }
            let mut output = marker(original, &issues[0].2);
            for (_, original, issue) in issues.iter().skip(1) {
                output.push_str(&marker(original, issue));
            }
            return output;
        }
        self.report.converted += 1;
        result.unwrap_or_default()
    }

    fn switch_binding(&self, position: usize) -> String {
        let mut binding = format!("_oxblade_switch_{position}");
        while self.source.contains(binding.trim_start_matches('_'))
            || self.translator.variables.contains_key(&binding)
        {
            binding.push('_');
        }
        binding
    }

    fn switch(
        &mut self,
        tokens: &[Token<'_>],
        start: usize,
        offset: usize,
    ) -> Option<(usize, String)> {
        let opening = &tokens[start];
        let Kind::Directive {
            args: Some(args), ..
        } = &opening.kind
        else {
            return None;
        };
        let mut depth = 1;
        let mut cases = Vec::new();
        let mut end = None;
        for (i, token) in tokens.iter().enumerate().skip(start + 1) {
            if let Kind::Directive { name, args } = &token.kind {
                match name.to_ascii_lowercase().as_str() {
                    "switch" => depth += 1,
                    "endswitch" => {
                        depth -= 1;
                        if depth == 0 {
                            end = Some(i);
                            break;
                        }
                    }
                    "case" if depth == 1 => {
                        if let Some(args) = args {
                            cases.push((
                                offset + token.start,
                                args.start,
                                &token.raw[args.clone()],
                            ));
                        }
                    }
                    _ => {}
                }
            }
        }
        let finish = end.unwrap_or(tokens.len() - 1);
        let position = offset + opening.start;
        let result = (|| {
            if end.is_none() {
                return Err(Issue(
                    "php-raw",
                    "close the PHP Blade switch before retrying migration. The case boundaries cannot be determined",
                ));
            }
            self.translator.line = self.line(position + args.start);
            let value = expression(&mut self.translator, &opening.raw[args.clone()], |t, e| {
                t.expr(e)
            })?;
            self.translator.check_php_calls(&value.code)?;
            let mut operands = Vec::new();
            for (position, arg_start, raw) in &cases {
                self.translator.line = self.line(position + arg_start);
                operands.push(expression(&mut self.translator, raw, |t, e| t.expr(e))?);
            }
            if operands
                .iter()
                .all(|operand| operand.ty == value.ty && matches!(value.ty, Ty::Int | Ty::Bool))
            {
                for ((pos, _, _), operand) in cases.iter().zip(operands) {
                    self.translator.check_php_calls(&operand.code)?;
                    self.case_operands.insert(*pos, operand.code);
                }
                return Ok((None, value.code));
            }
            // Rewrite the discriminant to the index of the first matching case. The switch
            // still owns fall-through, break, default placement, and rendered whitespace.
            let binding = self.switch_binding(position);
            let mut discriminant = String::new();
            for (i, operand) in operands.iter().enumerate() {
                discriminant.push_str(&format!(
                    "if php::loose_eq({binding}, {}) {{ {i} }} else ",
                    operand.code
                ));
            }
            if operands.is_empty() {
                discriminant = "-1".into();
            } else {
                discriminant.push_str("{ -1 }");
            }
            self.translator.check_php_calls(&discriminant)?;
            for (i, (pos, _, _)) in cases.iter().enumerate() {
                self.case_operands.insert(*pos, i.to_string());
            }
            Ok((
                Some(format!("@let({binding} = {})", value.code)),
                discriminant,
            ))
        })();
        match result {
            Ok((prefix, subject)) => {
                self.scopes.push(TemplateScope {
                    closer: "endswitch".into(),
                    rendered_closer: None,
                    conditional: false,
                    exits: Vec::new(),
                    exhaustive: false,
                    state: self.translator.scope(),
                    start: position,
                    end: position + opening.raw.len(),
                });
                self.translator.controls.push(Control {
                    switch: true,
                    offset: position,
                    ..Control::default()
                });
                self.translator.reachable = false;
                self.report.converted += 1;
                Some((
                    start,
                    format!(
                        "{}{}",
                        prefix.unwrap_or_default(),
                        replace(opening.raw, args.clone(), &subject)
                    ),
                ))
            }
            Err(issue) => {
                let last = &tokens[finish];
                let original = &self.source[position..offset + last.start + last.raw.len()];
                self.issue(position, original, &issue);
                Some((finish, marker(original, &issue)))
            }
        }
    }
}

fn php_code(lines: &[String], prefix: &str) -> String {
    let code = lines.join("\n    ").replace('\n', &format!("\n{prefix}"));
    format!("@code\n{prefix}    {code}\n{prefix}@endcode")
}

fn loop_body<'a>(source: &'a str, tokens: &[Token<'a>], index: usize) -> Option<&'a str> {
    let opening = &tokens[index];
    let Kind::Directive { name, .. } = opening.kind else {
        return None;
    };
    if !name.eq_ignore_ascii_case("foreach") && !name.eq_ignore_ascii_case("forelse") {
        return None;
    }
    let body_start = opening.start + opening.raw.len();
    let mut depth = 1;
    for token in &tokens[index + 1..] {
        let Kind::Directive { name, ref args } = token.kind else {
            continue;
        };
        match name.to_ascii_lowercase().as_str() {
            "foreach" | "forelse" | "for" | "while" => depth += 1,
            "endforeach" | "endforelse" | "endfor" | "endwhile" => depth -= 1,
            "empty" if depth == 1 && args.is_none() => return source.get(body_start..token.start),
            _ => {}
        }
        if depth == 0 {
            return source.get(body_start..token.start);
        }
    }
    None
}

const SYNTHETIC: &str = "__oxblade_args";

fn expression<T>(
    translator: &mut Translator<'_>,
    raw: &str,
    run: impl FnOnce(&mut Translator<'_>, &Expression<'_>) -> Result<T>,
) -> Result<T> {
    let source = format!("<?php\n({raw}\n);");
    with_php(translator, &source, "", |t, stmts| {
        let [Statement::OpeningTag(_), Statement::Expression(stmt)] = stmts else {
            return Err(UNSUPPORTED);
        };
        let Expression::Parenthesized(p) = stmt.expression else {
            return Err(UNSUPPORTED);
        };
        run(t, p.expression)
    })
}

fn with_php<T>(
    translator: &mut Translator<'_>,
    source: &str,
    directive: &str,
    run: impl FnOnce(&mut Translator<'_>, &[Statement<'_>]) -> Result<T>,
) -> Result<T> {
    let mut local = Translator {
        source,
        ..Translator::new(translator.config, translator.object_bearing)
    };
    local.restore(translator.scope());
    local.mutable = translator.mutable.clone();
    local.widening = translator.widening.clone();
    local.aliases = translator.aliases.clone();
    let result = parse(source, |stmts| {
        Fragment {
            source,
            line: translator.line,
            directive,
        }
        .scan(stmts, &translator.model_locals(), &mut translator.findings);
        run(&mut local, stmts)
    });
    if result.is_ok() {
        translator.restore(local.scope());
        translator.aliases = local.aliases;
        translator.loop_header = local.loop_header;
    }
    translator.warnings.extend(local.warnings);
    result
}

fn directive_with_body(
    translator: &mut Translator<'_>,
    directive: &str,
    raw: &str,
    loop_body: Option<&str>,
    extension: Option<ExtensionDirective<'_>>,
    offset: usize,
) -> Result<String> {
    match (directive, extension) {
        ("foreach" | "forelse" | "for", None) => {
            let keyword = if directive == "for" { "for" } else { "foreach" };
            let source = format!("<?php\n{keyword} ({raw}\n) {{}}");
            with_php(translator, &source, directive, |t, stmts| match stmts {
                [Statement::OpeningTag(_), Statement::Foreach(node)] => {
                    t.foreach(node, LoopBody::Blade(loop_body))
                }
                [Statement::OpeningTag(_), Statement::For(node)] => t.for_loop(node, offset),
                _ => Err(UNSUPPORTED),
            })
        }
        ("unset", None) => {
            let source = format!("<?php\nunset({raw}\n);");
            with_php(translator, &source, directive, |t, stmts| {
                let [Statement::OpeningTag(_), Statement::Unset(unset)] = stmts else {
                    return Err(UNSUPPORTED);
                };
                let names = unset
                    .values
                    .iter()
                    .map(|e| direct(e).map(name).ok_or(UNSUPPORTED))
                    .collect::<Result<Vec<_>>>()?;
                for name in &names {
                    t.variables.remove(name);
                    t.declared.remove(name);
                    t.mutable_locals.remove(name);
                    t.literal_strings.remove(name);
                }
                Ok(names.join(", "))
            })
        }
        _ => with_directive_arguments(translator, directive, raw, |t, args| {
            if let Some(extension) = extension {
                if let ExtensionDirective::Closure(_) = extension {
                    return closure_header(t, args);
                }
                if matches!(extension, ExtensionDirective::IncludeAlias) {
                    return include_directive_args(t, args, 0, false);
                }
                Ok(join(&t.arguments(args)?))
            } else {
                directive_args(t, directive, args)
            }
        }),
    }
}

/// Translates the header of a closure directive: a target, then parameters that may carry
/// a default. Each is a plain variable; a default follows the expression rules.
fn closure_header(t: &mut Translator<'_>, args: &ArgumentList<'_>) -> Result<String> {
    let mut parts = Vec::new();
    let mut target_name = None;
    for (index, argument) in args.arguments.iter().enumerate() {
        let (target, default) = match argument {
            Argument::Positional(p) if p.ellipsis.is_none() => match p.value {
                Expression::Assignment(a) if a.operator.is_assign() => (direct(a.lhs), Some(a.rhs)),
                value => (direct(value), None),
            },
            _ => (None, None),
        };
        let Some(target) = target else {
            return Err(Issue(
                "closure-header",
                "give the target and the parameters plain variable names, with defaults as expressions. A type, a reference, unpacking or a named argument needs a port",
            ));
        };
        let target = name(target);
        if index == 0 {
            if default.is_some() {
                return Err(Issue(
                    "closure-header",
                    "the target of a closure directive is a variable, not a parameter with a default",
                ));
            }
            target_name = Some(target.clone());
        }
        match default {
            Some(default) => parts.push(format!("{target} = {}", t.expr(default)?.code)),
            None => parts.push(target),
        }
    }
    let Some(target_name) = target_name else {
        return Err(Issue(
            "closure-header",
            "the closure directive needs its target",
        ));
    };
    // Calls of the target follow the call rules from here on and return HTML.
    t.variables.insert(target_name.clone(), Ty::TemplateClosure);
    t.declared.insert(target_name);
    Ok(parts.join(", "))
}

fn with_directive_arguments(
    translator: &mut Translator<'_>,
    directive: &str,
    raw: &str,
    run: impl FnOnce(&mut Translator<'_>, &ArgumentList<'_>) -> Result<String>,
) -> Result<String> {
    let source = format!("<?php\n{SYNTHETIC}({raw}\n);");
    with_php(translator, &source, directive, |t, stmts| {
        let [Statement::OpeningTag(_), Statement::Expression(stmt)] = stmts else {
            return Err(UNSUPPORTED);
        };
        let Expression::Call(Call::Function(call)) = stmt.expression else {
            return Err(UNSUPPORTED);
        };
        run(t, &call.argument_list)
    })
}

fn directive_args(
    t: &mut Translator<'_>,
    directive: &str,
    args: &ArgumentList<'_>,
) -> Result<String> {
    let arg = |i| -> Result<&Expression<'_>> {
        match args.arguments.nodes.get(i) {
            Some(Argument::Positional(p)) if p.ellipsis.is_none() => Ok(p.value),
            _ => Err(UNSUPPORTED),
        }
    };
    match directive {
        "props" | "aware" if args.arguments.len() == 1 => {
            let a = arg(0)?;
            match a {
                Expression::Array(a) => props(t, a.elements.iter()),
                Expression::LegacyArray(a) => props(t, a.elements.iter()),
                _ => Err(UNSUPPORTED),
            }
        }
        "class" | "style" if args.arguments.len() == 1 => match arg(0)? {
            Expression::Array(a) => Ok(t.array(a.elements.iter(), true)?.code),
            Expression::LegacyArray(a) => Ok(t.array(a.elements.iter(), true)?.code),
            e => Ok(t.expr(e)?.code),
        },
        "isset" if (0..args.arguments.len()).any(|i| arg(i).is_ok_and(has_offset_receiver)) => (0
            ..args.arguments.len())
            .map(|i| Ok(format!("if {} {{ true }}", t.isset(arg(i)?)?)))
            .collect::<Result<Vec<_>>>()
            .map(|args| args.join(", ")),
        "empty" if args.arguments.len() == 1 => {
            if let Expression::ArrayAccess(a) = ungroup(arg(0)?) {
                return Ok(format!(
                    "if !{} {{ 'set' }}",
                    t.offset(a, "offset_empty")?.code
                ));
            }
            let v = t.optional_expr(arg(0)?)?;
            if v.ty.is_php_collection() && v.ty.required_collection() == v.ty {
                return Ok(format!("(|_| 'set')({})", v.code));
            }
            if matches!(v.ty, Ty::List | Ty::Map) {
                return Ok(v.code);
            }
            let truth = t.truth(Value::new(format!("({} ?? None)", v.code), Ty::Unknown));
            Ok(format!("if {truth} {{ 'set' }} else {{ None }}"))
        }
        "while" if args.arguments.len() == 1 => t.loop_condition(arg(0)?),
        "if" | "elseif" | "unless" | "checked" | "selected" | "disabled" | "readonly"
        | "required" | "bool" | "break" | "continue"
            if args.arguments.len() == 1 =>
        {
            let v = t.expr(arg(0)?)?;
            if matches!(directive, "break" | "continue")
                && let Ok(depth) = v.code.parse::<i64>()
                && {
                    let raw = t.raw(arg(0)?);
                    raw.strip_prefix('-')
                        .unwrap_or(raw)
                        .bytes()
                        .all(|b| b.is_ascii_digit())
                }
            {
                return Ok(depth.max(1).to_string());
            }
            Ok(t.truth(v))
        }
        "include" | "includeif" | "includefirst" | "includeisolated" | "extends"
        | "extendsfirst" | "component" | "componentfirst" => {
            include_directive_args(t, args, 1, false)
        }
        "includewhen" | "includeunless" => include_directive_args(t, args, 2, true),
        "each" => each_directive_args(t, args),
        "pushif" | "elsepushif" | "fragmentif" => {
            let mut values = t.arguments(args)?;
            if let Some(first) = values.first_mut() {
                let value = std::mem::replace(first, Value::new("", Ty::Unknown));
                first.code = t.truth(value);
            }
            Ok(join(&values))
        }
        "lang" | "choice" => {
            let mut values = t.arguments(args)?;
            translation_arguments(directive, &mut values);
            Ok(join(&values))
        }
        "json" | "js" => {
            let mut values = vec![encoded(t, arg(0)?)?];
            if args.arguments.len() >= 2 {
                let flags = json_flags(t, arg(1)?)?;
                values.push(format!("[{}]", flags.join(", ")));
            }
            if args.arguments.len() >= 3 {
                values.push(t.expr(arg(2)?)?.code);
            }
            Ok(values.join(", "))
        }
        "use" => {
            let class = literal_string(arg(0)?).ok_or(UNSUPPORTED)?;
            let alias = if args.arguments.len() == 2 {
                Some(
                    literal_string(arg(1)?)
                        .filter(|s| identifier(s))
                        .ok_or(UNSUPPORTED)?,
                )
            } else {
                None
            };
            t.import(class, alias)?.ok_or(Issue(
                "static-call",
                "remove this import and use the built-in helper path directly. There is no Rust type to import for the PHP alias",
            ))
        }
        "method" if args.arguments.len() == 1 => {
            let input = arg(0)?;
            if let Expression::Call(Call::Function(call)) = input
                && t.raw(call.function).eq_ignore_ascii_case("e")
                && Translator::mapped(&t.config.helpers, "e").is_none()
                && let [Argument::Positional(value)] = call.argument_list.arguments.as_slice()
                && value.ellipsis.is_none()
            {
                // Oxblade's @method escapes its argument; in PHP that escape is explicit.
                return Ok(t.expr(value.value)?.code);
            }
            Ok(t.expr(input)?.code)
        }
        "inject" => {
            let binding = literal_string(arg(0)?).ok_or(UNSUPPORTED)?;
            let class = arg(1)?;
            let class = literal_string(class)
                .or_else(|| {
                    if let Expression::Access(Access::ClassConstant(c)) = class
                        && t.raw(&c.constant).eq_ignore_ascii_case("class")
                    {
                        return Some(t.raw(c.class));
                    }
                    None
                })
                .ok_or(UNSUPPORTED)?;
            let path = Translator::mapped(&t.config.classes, &t.class(class)).ok_or(Issue(
                "static-call",
                "map the injected class in [classes] to a registered Rust service type. The converter cannot choose the application binding",
            ))?;
            let binding = name(binding);
            t.declared.insert(binding.clone());
            t.mutable_locals.remove(&binding);
            t.literal_strings.remove(&binding);
            Ok(format!("{binding}: {path}"))
        }
        _ => Ok(join(&t.arguments(args)?)),
    }
}

fn include_directive_args(
    t: &mut Translator<'_>,
    args: &ArgumentList<'_>,
    data_index: usize,
    truth_first: bool,
) -> Result<String> {
    let mut values = Vec::with_capacity(args.arguments.len());
    for (index, argument) in args.arguments.iter().enumerate() {
        let Argument::Positional(p) = argument else {
            return Err(INCLUDE_DATA_DYNAMIC);
        };
        if p.ellipsis.is_some() {
            return Err(INCLUDE_DATA_DYNAMIC);
        }
        let value = if index == data_index {
            t.include_data(p.value)?
        } else if truth_first && index == 0 {
            let condition = t.expr(p.value)?;
            Value::new(t.truth(condition), Ty::Bool)
        } else {
            t.expr(p.value)?
        };
        values.push(value);
    }
    Ok(join(&values))
}

fn each_directive_args(t: &mut Translator<'_>, args: &ArgumentList<'_>) -> Result<String> {
    let mut values = Vec::with_capacity(args.arguments.len());
    for (index, argument) in args.arguments.iter().enumerate() {
        let Argument::Positional(p) = argument else {
            return Err(UNSUPPORTED);
        };
        if p.ellipsis.is_some() {
            return Err(UNSUPPORTED);
        }
        let value = if index == 2 {
            t.each_item_name(p.value)?
        } else {
            t.expr(p.value)?
        };
        values.push(value);
    }
    Ok(join(&values))
}

fn props<'a>(
    t: &mut Translator<'_>,
    fields: impl Iterator<Item = &'a ArrayElement<'a>>,
) -> Result<String> {
    let mut props = Vec::new();
    for field in fields {
        let (key, default) = match field {
            ArrayElement::Value(v) => (prop_name(v.value)?, None),
            ArrayElement::KeyValue(kv) => (prop_name(kv.key)?, Some(t.expr(kv.value)?)),
            _ => return Err(UNSUPPORTED),
        };
        let declared = t.config.types.get(&key).copied().unwrap_or(Ty::Unknown);
        let nullable = default.as_ref().is_some_and(|value| value.ty == Ty::None);
        t.variables.insert(
            key.clone(),
            match declared {
                Ty::Unknown
                    if default.as_ref().is_some_and(|value| {
                        matches!(value.ty, Ty::Bool | Ty::Float | Ty::Number)
                    }) =>
                {
                    Ty::PhpValue
                }
                declared if nullable => declared.nullable(),
                declared => declared,
            },
        );
        let annotation = match declared.prop_annotation() {
            Some(ty) if nullable => format!(": Option<{ty}>"),
            Some(ty) => format!(": {ty}"),
            None => {
                if default.is_some() && declared == Ty::Unknown {
                    t.warn(format!(
                        "Prop `{key}` stays untyped because its default does not establish a type. Declare its type in [types] if all callers agree.",
                    ));
                }
                String::new()
            }
        };
        let default = default.map_or_else(String::new, |value| format!(" = {}", value.code));
        props.push(format!("{key}{annotation}{default}"));
    }
    Ok(props.join(", "))
}

fn prop_name(e: &Expression<'_>) -> Result<String> {
    literal_string(e)
        .map(name)
        .filter(|s| identifier(s))
        .ok_or(Issue("php-raw", "list the props as literal identifiers or declare them in the component. The prop contract must be static"))
}

fn encoded(t: &mut Translator<'_>, e: &Expression<'_>) -> Result<String> {
    if let Expression::Call(Call::Method(m)) = e {
        let method = t.raw(&m.method).to_ascii_lowercase();
        if method == "filter" || method == "reject" {
            let receiver = t.expr(m.object)?;
            if receiver.ty.is_php_collection() {
                return Ok(t.expr(e)?.code);
            }
            let args = t.arguments(&m.argument_list)?;
            if method == "filter" && args.is_empty() {
                return Ok(format!("php::array_filter({})", receiver.code));
            }
            if method == "filter"
                && let [Argument::Positional(callback)] = m.argument_list.arguments.as_slice()
            {
                if matches!(callback.value, Expression::Literal(Literal::Null(_))) {
                    return Ok(format!("php::array_filter({})", receiver.code));
                }
                if closure_arity(callback.value).is_some_and(|arity| arity <= 1) {
                    return Ok(format!(
                        "php::array_filter({}, {})",
                        receiver.code,
                        join(&args)
                    ));
                }
            }
            return Err(Issue(
                "collection-keys",
                "prepare this filtered collection in the view model and preserve its original keys or specify explicit reindexing. JSON shape depends on those keys",
            ));
        }
    }
    Ok(t.expr(e)?.code)
}

fn json_flags(t: &Translator<'_>, e: &Expression<'_>) -> Result<Vec<&'static str>> {
    match e {
        Expression::Binary(b) if matches!(b.operator, BinaryOperator::BitwiseOr(_)) => {
            let mut lhs = json_flags(t, b.lhs)?;
            lhs.extend(json_flags(t, b.rhs)?);
            Ok(lhs)
        }
        Expression::Parenthesized(p) => json_flags(t, p.expression),
        Expression::Literal(Literal::Integer(i)) if i.value == Some(0) => Ok(Vec::new()),
        _ => {
            let flag = match t.raw(e).trim_start_matches('\\') {
                "JSON_HEX_TAG" => "hex_tag",
                "JSON_HEX_AMP" => "hex_amp",
                "JSON_HEX_APOS" => "hex_apos",
                "JSON_HEX_QUOT" => "hex_quot",
                "JSON_FORCE_OBJECT" => "force_object",
                "JSON_NUMERIC_CHECK" => "numeric_check",
                "JSON_PRETTY_PRINT" => "pretty_print",
                "JSON_UNESCAPED_SLASHES" => "unescaped_slashes",
                "JSON_UNESCAPED_UNICODE" => "unescaped_unicode",
                "JSON_PARTIAL_OUTPUT_ON_ERROR" => "partial_output_on_error",
                "JSON_PRESERVE_ZERO_FRACTION" => "preserve_zero_fraction",
                "JSON_UNESCAPED_LINE_TERMINATORS" => "unescaped_line_terminators",
                "JSON_INVALID_UTF8_IGNORE" => "invalid_utf8_ignore",
                "JSON_INVALID_UTF8_SUBSTITUTE" => "invalid_utf8_substitute",
                "JSON_THROW_ON_ERROR" => "throw_on_error",
                _ => {
                    return Err(Issue(
                        "php-raw",
                        "choose supported literal encoding flags or encode the value in application code. The flag mask cannot be determined statically",
                    ));
                }
            };
            Ok(vec![flag])
        }
    }
}

fn preserve_padding(original: &str, code: &str) -> String {
    let left = original.len() - original.trim_start().len();
    let end = original.trim_end().len().max(left);
    format!("{}{code}{}", &original[..left], &original[end..])
}

fn replace(raw: &str, range: Range<usize>, value: &str) -> String {
    format!("{}{value}{}", &raw[..range.start], &raw[range.end..])
}

fn marker(raw: &str, issue: &Issue) -> String {
    if raw.contains("--}}") {
        // A Blade comment cannot contain its own closer. A string keeps it intact.
        return format!("{{{{ {} }}}}", fallback_expr(raw, issue, '\''));
    }
    if raw.is_empty() {
        return format!("{{{{-- RUST-BLADE-TODO({}): {} --}}}}", issue.0, issue.1);
    }
    format!(
        "{{{{-- RUST-BLADE-TODO({}): {}\n{raw}\n--}}}}",
        issue.0, issue.1
    )
}

fn mutable_bindings(source: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut mutable = BTreeSet::new();
    for (pos, _) in source.match_indices('$') {
        let tail = &source[pos + 1..];
        let len = tail
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        if len == 0 {
            continue;
        }
        let binding = name(&tail[..len]);
        let rest = tail[len..].trim_start();
        let prefix = source[..pos].trim_end();
        let mut after_index = rest;
        while after_index.starts_with('[') {
            let Some(close) = reader::balanced(after_index, 0) else {
                break;
            };
            after_index = after_index[close + 1..].trim_start();
        }
        let plain_assignment = |rest: &str| {
            rest.starts_with('=') && !rest.starts_with("==") && !rest.starts_with("=>")
        };
        if (after_index.len() < rest.len() && plain_assignment(after_index))
            || ["+=", "-=", "*=", "/=", "%=", ".=", "??=", "++", "--", "[]"]
                .iter()
                .any(|op| rest.starts_with(op))
            || prefix.ends_with("++")
            || prefix.ends_with("--")
            || (plain_assignment(rest) && !seen.insert(binding.clone()))
        {
            mutable.insert(binding);
        }
    }
    mutable
}

pub(crate) fn attr_end(raw: &str, mut pos: usize, quote: char) -> usize {
    while pos < raw.len() {
        let tail = &raw[pos..];
        if tail.starts_with(quote) {
            break;
        }
        if tail.starts_with(['@', '{'])
            && let Some((len, _)) = reader::at(tail, raw[..pos].chars().next_back())
        {
            pos += len;
        } else if let Some(ch) = tail.chars().next() {
            pos += ch.len_utf8();
        }
    }
    pos
}

fn fallback_expr_in_attribute(
    raw: &str,
    issue: &Issue,
    outer_quote: char,
    inner_quote: char,
) -> String {
    fallback_expr(raw, issue, inner_quote)
        .replace(outer_quote, &format!("\\u{{{:x}}}", u32::from(outer_quote)))
}

#[derive(Clone, Copy)]
enum ExtensionDirective<'a> {
    Inline,
    IncludeAlias,
    /// A package's block directive whose body becomes a callable value.
    Closure(&'a str),
    Open(&'a str),
    Branch(&'a str),
    Close,
}

fn extension_directive<'a>(
    extensions: &Extensions,
    name: &'a str,
) -> Option<ExtensionDirective<'a>> {
    use ExtensionDirective::*;
    if extensions.directives.contains(name) {
        return Some(Inline);
    }
    if extensions.include_aliases.contains(name) {
        return Some(IncludeAlias);
    }
    if extensions.closures.contains(name) {
        return Some(Closure(name));
    }
    if name
        .strip_prefix("end")
        .is_some_and(|open| extensions.closures.contains(open))
    {
        return Some(Close);
    }
    if extensions.conditions.contains(name) {
        return Some(Open(name));
    }
    let registered_suffix = |prefix| {
        name.strip_prefix(prefix)
            .filter(|condition| extensions.conditions.contains(*condition))
    };
    registered_suffix("unless")
        .map(Open)
        .or_else(|| registered_suffix("else").map(Branch))
        .or_else(|| registered_suffix("end").map(|_| Close))
}

fn blade_jump(name: &str) -> Option<Jump> {
    match name {
        "break" => Some(Jump::Break),
        "continue" => Some(Jump::Continue),
        _ => None,
    }
}

fn loop_closer(name: &str) -> bool {
    matches!(name, "endwhile" | "endfor" | "endforeach" | "endforelse")
}

fn conditional_closer(name: &str) -> bool {
    matches!(name, "endif" | "endunless" | "endisset" | "endempty")
}

fn guarded_branch(directive: &str) -> Option<&'static str> {
    Some(match directive {
        "elseauth" => "endauth",
        "elseguest" => "endguest",
        "elsecan" => "endcan",
        "elsecanany" => "endcanany",
        "elsecannot" => "endcannot",
        "elsepush" | "elsepushif" => "endpushif",
        _ => return None,
    })
}

fn scope_closer(directive: &str) -> Option<&'static str> {
    Some(match directive {
        "if" | "hassection" | "sectionmissing" | "hasstack" => "endif",
        "unless" => "endunless",
        "isset" => "endisset",
        "empty" => "endempty",
        "error" => "enderror",
        "auth" => "endauth",
        "guest" => "endguest",
        "can" => "endcan",
        "canany" => "endcanany",
        "cannot" => "endcannot",
        "env" => "endenv",
        "production" => "endproduction",
        "session" => "endsession",
        "context" => "endcontext",
        "once" => "endonce",
        "pushif" => "endpushif",
        "for" => "endfor",
        "foreach" => "endforeach",
        "forelse" => "endforelse",
        "while" => "endwhile",
        _ => return None,
    })
}

fn import_statements(t: &mut Translator<'_>, items: &UseItems<'_>) -> Result<String> {
    let UseItems::Sequence(sequence) = items else {
        return Err(Issue(
            "static-call",
            "split the imports and map each required class in [classes] or call in [helpers]. Oxblade does not import PHP functions and constants",
        ));
    };
    let mut imports = String::new();
    for item in sequence.items.iter() {
        let class = t.raw(&item.name);
        let alias = item.alias.as_ref().map(|alias| t.raw(&alias.identifier));
        if let Some(path) = t.import(class, alias)? {
            imports.push_str(&format!("@use({path})"));
        }
    }
    Ok(imports)
}
