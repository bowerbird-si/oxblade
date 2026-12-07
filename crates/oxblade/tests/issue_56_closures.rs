#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

//! Template closures (oxblade issue 56), against the bytes Laravel produces for the same
//! templates through a package whose block directive stores its body in a variable.

use oxblade::{
    closures::{ClosureHeader, ClosureHeaderError, ClosureParameter, ClosureStyle},
    engine::{Environment, EnvironmentBuilder, Limits, Options},
    error::ErrorKind,
    loader::MemoryLoader,
    region::Registration,
    value::{Value, ValueMap},
};

const REG: Registration = Registration::new("test.closures", "1");

/// Eight spaces before the body, a newline and twelve spaces after it, and eight spaces
/// where the block stands: the framing of the directive these tests port.
const LEAD: &str = "        ";
const TRAIL: &str = "\n            ";
const SITE: &str = "        ";

fn style(lead: &str, trail: &str, at_site: &str) -> ClosureStyle {
    ClosureStyle {
        lead: lead.into(),
        trail: trail.into(),
        at_site: at_site.into(),
    }
}

/// What one call returns for a body.
fn captured(body: &str) -> String {
    format!("{LEAD}{body}{TRAIL}")
}

/// Splits an opener at top-level commas, respecting quotes and brackets.
fn split(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    let mut quote = None;
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if let Some(active) = quote {
            if byte == b'\\' {
                index += 1;
            } else if byte == active {
                quote = None;
            }
        } else {
            match byte {
                b'\'' | b'"' => quote = Some(byte),
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth = depth.saturating_sub(1),
                b',' if depth == 0 => {
                    parts.push(text[start..index].trim());
                    start = index + 1;
                }
                _ => {}
            }
        }
        index += 1;
    }
    parts.push(text[start..].trim());
    parts
}

/// Parses `target, param, param = default` with byte offsets into the opener text.
fn parse_header(opener: &str) -> Result<ClosureHeader, ClosureHeaderError> {
    let reject = |message: &str, offset: usize| ClosureHeaderError {
        message: message.into(),
        offset,
    };
    let position = |part: &str| opener.find(part).unwrap_or(0);
    let mut parts = split(opener).into_iter();
    let target = parts.next().unwrap_or("");
    if target.is_empty() {
        return Err(reject("the target is missing", 0));
    }
    let mut parameters = Vec::new();
    for part in parts {
        let part = part.trim();
        if let Some((name, default)) = part.split_once('=') {
            let name = name.trim();
            if name.is_empty() || default.trim().is_empty() {
                return Err(reject(
                    "a parameter needs a name and a default",
                    position(part),
                ));
            }
            let default_at = part.rfind('=').unwrap_or(0) + 1;
            let default_start =
                position(part) + default_at + (default.len() - default.trim_start().len());
            parameters.push(ClosureParameter {
                name: name.into(),
                offset: position(part),
                default: Some(default_start..default_start + default.trim().len()),
            });
        } else if part.is_empty() {
            if parameters.is_empty() {
                continue;
            }
            return Err(reject("a parameter name is missing", position(part)));
        } else {
            parameters.push(ClosureParameter {
                name: part.into(),
                offset: position(part),
                default: None,
            });
        }
    }
    Ok(ClosureHeader {
        target: target.into(),
        target_offset: 0,
        parameters,
    })
}

fn builder(loader: MemoryLoader) -> EnvironmentBuilder<MemoryLoader> {
    Environment::builder(loader)
        .closure_directive(
            "capture",
            "endcapture",
            REG,
            style(LEAD, TRAIL, SITE),
            parse_header,
        )
        .unwrap()
}

fn engine() -> Environment<MemoryLoader> {
    builder(MemoryLoader::new()).build()
}

fn render(template: &str, data: ValueMap<'_>) -> oxblade::error::Result<String> {
    engine().render_str(template, data)
}

fn text(template: &str) -> oxblade::error::Result<String> {
    render(template, Default::default())
}

fn data<'a>(pairs: &[(&'a str, Value<'a>)]) -> ValueMap<'a> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).into(), value.clone()))
        .collect()
}

fn two_items() -> ValueMap<'static> {
    data(&[(
        "items",
        Value::List(vec![Value::string("a"), Value::string("b")]),
    )])
}

#[test]
fn readme_example_matches_laravel_bytes() {
    let template = concat!(
        "@capture(hello, name, greeting = 'Hello')\n",
        "    {{ greeting }}, {{ name }}!\n",
        "@endcapture\n",
        "\n",
        "{{ hello('sky') }}\n",
        "{{ hello('sea', 'Yo') }}\n",
    );
    assert_eq!(
        text(template).unwrap(),
        "Hello, sky!\n\n            \n        \n    Yo, sea!\n\n            \n"
    );
}

#[test]
fn zero_arguments_and_view_data() {
    assert_eq!(
        render(
            "@capture(hello)\n    Hello, {{ name }}!\n@endcapture\n\nA: {{ hello() }}\n",
            data(&[("name", Value::string("world"))])
        )
        .unwrap(),
        format!("A: {}\n", captured("\n    Hello, world!\n"))
    );
}

#[test]
fn the_body_is_verbatim_crlf_included() {
    assert_eq!(
        text("@capture(f)\r\n    x\r\n@endcapture\r\n{{ f() }}").unwrap(),
        format!("x\r\n{TRAIL}")
    );
    // The indentation before the directives is text like any other.
    assert_eq!(
        text("A\n  @capture(f)\n    x\n  @endcapture\nB: {{ f() }}").unwrap(),
        format!("A\n  {SITE}\nB: {}", captured("\n    x\n  "))
    );
}

#[test]
fn body_runs_only_when_called() {
    assert_eq!(
        text("@capture(f) {{ nope }} @endcapture\nA: x\n").unwrap(),
        "A: x\n"
    );
    let error = text("@capture(f) {{ nope }} @endcapture\nA: {{ f() }}\n").unwrap_err();
    assert_eq!(error.kind, ErrorKind::Render);
    assert!(error.to_string().contains("nope"), "{error}");
}

#[test]
fn parameters_shadow_the_scope_and_defaults_are_expressions() {
    assert_eq!(
        text(concat!(
            "@let(name = 'sky')\n",
            "@capture(hello, name)\n    Hello, {{ name }}!\n@endcapture\n\n",
            "{{ hello('ray') }}\n"
        ))
        .unwrap(),
        "Hello, ray!\n\n            \n"
    );
    assert_eq!(
        text(concat!(
            "@let(who = 'sky')\n",
            "@capture(f, a, b = who + '!')\n    [{{ a }}|{{ b }}]\n@endcapture\n\n",
            "{{ f(1) }}\n"
        ))
        .unwrap(),
        "[1|sky!]\n\n            \n"
    );
    // A default that does not parse points into the opener.
    let error = text("@capture(f, a = who +) x @endcapture\n{{ f() }}\n").unwrap_err();
    assert_eq!(error.kind, ErrorKind::Syntax, "{error}");
    let span = error.span.expect("the error has a span");
    assert!(span.end <= 27, "{error}");
}

#[test]
fn too_few_arguments_names_the_closure_and_the_count() {
    let error =
        text("@capture(f, a, b)\n    [{{ a }}|{{ b }}]\n@endcapture\n\n{{ f(1) }}\n").unwrap_err();
    assert_eq!(error.kind, ErrorKind::Render);
    let message = error.to_string();
    assert!(
        message.contains("too few arguments to `f`: 2 required, 1 given"),
        "{message}"
    );
    // Every position up to the last parameter without a default is mandatory.
    let error =
        text("@capture(f, a = 'A', b)\n    x\n@endcapture\n\n{{ f('only') }}\n").unwrap_err();
    assert!(
        error
            .to_string()
            .contains("too few arguments to `f`: 2 required, 1 given"),
        "{error}"
    );
    // Extra arguments are ignored.
    assert_eq!(
        text("@capture(f, a)\n    [{{ a }}]\n@endcapture\n\n{{ f(1, 2, 3) }}\n").unwrap(),
        "[1]\n\n            \n"
    );
}

#[test]
fn printing_without_a_call_is_an_error() {
    for template in [
        "@capture(f) x @endcapture\nA: {{ f }}\n",
        "@capture(f) x @endcapture\nA: {!! f !!}\n",
    ] {
        let error = text(template).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("captured block `f` is not printed; call it: `f()`"),
            "{error}"
        );
    }
}

#[test]
fn the_scope_is_copied_when_the_block_runs() {
    assert_eq!(
        text(concat!(
            "@let(mut name = 'sky')\n",
            "@capture(hello)\n    Hello, {{ name }}!\n@endcapture\n",
            "@code(name = 'river')\n",
            "A: {{ hello() }}\nB: {{ name }}\n"
        ))
        .unwrap(),
        format!("A: {}\nB: river\n", captured("\n    Hello, sky!\n"))
    );
    // Each loop iteration captures its own values; the last one survives.
    assert_eq!(
        render(
            concat!(
                "@foreach (item in items)\n",
                "    @capture(f)\n        [{{ loop.index }}:{{ item }}]\n    @endcapture\n",
                "@endforeach\n",
                "A: {{ f() }}\n"
            ),
            two_items()
        )
        .unwrap(),
        format!("A: {}\n", captured("\n        [1:b]\n    "))
    );
    // A first capture cannot call itself; a redefinition calls the previous closure.
    let error = text("@capture(f)\n    [{{ f() }}]\n@endcapture\nA: {{ f() }}\n").unwrap_err();
    assert!(
        error.to_string().contains("unknown function `f`"),
        "{error}"
    );
    let first = captured(" one ");
    let second = captured(&format!("\n    [prev: {first}]\n"));
    assert_eq!(
        text(concat!(
            "@capture(f) one @endcapture\n",
            "@capture(f)\n    [prev: {{ f() }}]\n@endcapture\n",
            "A: {{ f() }}\n"
        ))
        .unwrap(),
        format!("A: {second}\n")
    );
}

#[test]
fn the_binding_outlives_the_block_it_was_defined_in() {
    assert_eq!(
        text(
            "@if (true)\n    @capture(hello, name)\n        Hi, {{ name }}!\n    @endcapture\n@endif\nA: {{ hello('x') }}\n"
        )
        .unwrap(),
        format!("A: {}\n", captured("\n        Hi, x!\n    "))
    );
    assert_eq!(
        render(
            concat!(
                "@foreach (item in items)\n",
                "    @capture(hello, suffix)\n        {{ item }}{{ suffix }}\n    @endcapture\n",
                "@endforeach\n",
                "A: {{ hello('?') }}\n"
            ),
            two_items()
        )
        .unwrap(),
        format!("A: {}\n", captured("\n        b?\n    "))
    );
}

#[test]
fn includes_layouts_and_isolated_includes() {
    let env = builder(
        MemoryLoader::new()
            .view(
                "definer",
                "@capture(inner) i @endcapture D: {{ inner() }}\n",
            )
            .view("layout", "<main>@yield('content')</main>L: {{ hello() }}")
            .view(
                "child",
                concat!(
                    "@capture(hello)\n    Hi\n@endcapture\n",
                    "@extends('layout')\n",
                    "@section('content')\n    C: {{ hello() }}\n@endsection\n"
                ),
            )
            .view("isolated", "I: {{ f() }}"),
    )
    .build();
    // An include keeps the caller's evaluator: the value is visible there, not here.
    assert_eq!(
        env.render_str("@include('definer')\n", Default::default())
            .unwrap(),
        format!("D: {}\n", captured(" i "))
    );
    let error = env
        .render_str(
            "@include('definer')\nA: {{ inner() }}\n",
            Default::default(),
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("unknown function `inner`"),
        "{error}"
    );
    // A layout extends the child's scope.
    assert_eq!(
        env.render("child", Default::default()).unwrap(),
        format!(
            "<main>    C: {}\n</main>L: {}",
            captured("\n    Hi\n"),
            captured("\n    Hi\n")
        )
    );
    // An isolated include sees the value only as given data.
    assert_eq!(
        env.render_str(
            "@capture(f) x @endcapture\n@includeIsolated('isolated', { f: f })\n",
            Default::default()
        )
        .unwrap(),
        format!("I: {}", captured(" x "))
    );
    let error = env
        .render_str(
            "@capture(f) x @endcapture\n@includeIsolated('isolated')\n",
            Default::default(),
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("unknown function `f`"),
        "{error}"
    );
}

#[test]
fn nesting_and_closures_as_values() {
    let inner = |parameter: &str| captured(&format!("\n        [{parameter}]\n    "));
    let both = |outer: &str| {
        format!(
            "{}{}",
            inner(&format!("{outer}1")),
            inner(&format!("{outer}2"))
        )
    };
    let outer = |value: &str| captured(&format!("\n    {SITE}\n    O({})\n", both(value)));
    assert_eq!(
        text(concat!(
            "@capture(outer, o)\n",
            "    @capture(inner, i)\n        [{{ o }}{{ i }}]\n    @endcapture\n",
            "    O({{ inner(1) }}{{ inner(2) }})\n@endcapture\n",
            "{{ outer('x') }}|{{ outer('y') }}\n"
        ))
        .unwrap(),
        format!("O({})\n{TRAIL}|{}\n", both("x"), outer("y"))
    );
    // Stored in a map and called through its key.
    assert_eq!(
        text(concat!(
            "@capture(hello, name)\n    Hello, {{ name }}!\n@endcapture\n",
            "@let(m = { a: hello, b: 'x' })\n",
            "A: {{ m['a']('M') }}|B: {{ m['b'] }}\n"
        ))
        .unwrap(),
        format!("A: {}|B: x\n", captured("\n    Hello, M!\n"))
    );
    // Called from an expression closure inside a collection callback.
    assert_eq!(
        text(concat!(
            "@capture(row, n)\n    <li>{{ n }}</li>\n@endcapture\n",
            "{{ [1, 2].map(|n| row(n)).join('|') }}\n"
        ))
        .unwrap(),
        format!(
            "&lt;li&gt;1&lt;/li&gt;\n{TRAIL}|{}\n",
            captured("\n    &lt;li&gt;2&lt;/li&gt;\n")
        )
    );
}

#[test]
fn stacks_and_once_keys_are_shared_with_the_caller() {
    let stacks = |pushed: &str, number: &str| {
        captured(&format!(
            "\n     {pushed}<script>{number}</script>x={number}\n"
        ))
    };
    assert_eq!(
        text(concat!(
            "@push('s')<b>outer</b>@endpush\n",
            "@capture(c, n)\n",
            "    @push('s')<script>{{ n }}</script>@endpush @stack('s')x={{ n }}\n",
            "@endcapture\n",
            "{{ c(1) }}{{ c(2) }}\nS: @stack('s')\n"
        ))
        .unwrap(),
        format!(
            "{}{}\nS: <b>outer</b><script>1</script><script>2</script>",
            stacks("<b>outer</b>", "1").trim_start(),
            stacks("<b>outer</b><script>1</script>", "2")
        )
    );
    // A once key claimed by the caller stays claimed in the body.
    let once = captured("\n     n=1\n");
    assert_eq!(
        text(concat!(
            "@once('k')<b>first</b>@endonce ",
            "@capture(c)\n    @once('k')<i>again</i>@endonce n=1\n@endcapture\n",
            "A: {{ c(1) }}\n"
        ))
        .unwrap(),
        format!("<b>first</b> {SITE}\nA: {once}\n")
    );
    // A key claimed in a body is claimed for the caller too.
    assert_eq!(
        text(concat!(
            "@capture(c)\n    @once('k')<i>first</i>@endonce\n@endcapture\n",
            "A: {{ c(1) }}{{ c(2) }}\nB: @once('k')<i>again</i>@endonce\n"
        ))
        .unwrap(),
        format!(
            "A: {}{}\nB: ",
            captured("\n    <i>first</i>"),
            captured("\n    ")
        )
    );
}

#[test]
fn sections_and_fragments_are_compile_errors_inside_a_body() {
    for (body, directive) in [
        ("@section('s')<b>s</b>@endsection", "@section"),
        ("@section('s', 'default')", "@section"),
        ("@parent", "@parent"),
        ("@yield('s')", "@yield"),
        ("@fragment('r')\n        x\n    @endfragment", "@fragment"),
        ("@hasSection('s')\n        y\n    @endif", "@hasSection"),
        (
            "@sectionMissing('s')\n        y\n    @endif",
            "@sectionMissing",
        ),
        ("@if (true)\n        @yield('s')\n    @endif", "@yield"),
    ] {
        let error = text(&format!(
            "@capture(f)\n    {body}\n@endcapture\nA: {{{{ f() }}}}\n"
        ))
        .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Compile, "{error}");
        assert!(
            error
                .to_string()
                .contains(&format!("{directive} cannot appear in a closure body")),
            "{error}"
        );
    }
    let error = text("@capture(f) @extends('layout') @endcapture\n").unwrap_err();
    assert!(
        error
            .to_string()
            .contains("@extends cannot appear in a closure body"),
        "{error}"
    );
}

#[test]
fn closers_drop_their_arguments_and_malformed_openers_fail_at_compile_time() {
    assert_eq!(
        text("@capture(f) x @endcapture(1, 2) {{ f() }}\n").unwrap(),
        format!("x {TRAIL}\n")
    );
    // A trailing comma is allowed.
    assert_eq!(
        text("@capture(f,) x @endcapture\n{{ f() }}\n").unwrap(),
        format!("x {TRAIL}\n")
    );
    for (template, expected) in [
        ("@capture\n    x\n@endcapture\n", "needs its target"),
        (
            "@if (false) @capture(f, b = ) x @endcapture @endif\n",
            "a parameter needs a name and a default",
        ),
    ] {
        let error = text(template).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Compile, "{error}");
        assert!(error.to_string().contains(expected), "{error}");
    }
    // A block that never closes is a parse error in any branch.
    let error = text("@if (false)\n  @capture(f) x\n@endif\nB").unwrap_err();
    assert_eq!(error.kind, ErrorKind::Parse, "{error}");
}

#[test]
fn a_capture_cannot_call_itself_past_the_depth_limit() {
    // Two closures that call each other through a shared map entry stop at the view depth:
    // the snapshot of `a` has no `m`, so the chain ends with an unknown name.
    let template = concat!(
        "@capture(a, n)\n    a{{ n }}@if (n > 0){{ m['b'](n - 1) }}@endif\n@endcapture\n",
        "@capture(b, n)\n    b{{ n }}@if (n > 0){{ m['a'](n - 1) }}@endif\n@endcapture\n",
        "@let(m = { a: a, b: b })\n",
        "A: {{ m['a'](3) }}\n"
    );
    let error = text(template).unwrap_err();
    assert!(
        error.to_string().contains("unknown function `m`")
            || error.to_string().contains("undefined"),
        "{error}"
    );
    // Each call is one view level: the view, the body, then the include.
    let env = builder(MemoryLoader::new().view("cell", "{{ n }}"))
        .options(Options {
            limits: Limits {
                depth: 2,
                ..Limits::default()
            },
            ..Options::default()
        })
        .build();
    let error = env
        .render_str(
            "@capture(row, n)\n    @include('cell', { n: n })\n@endcapture\nA: {{ row(1) }}\n",
            Default::default(),
        )
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
}

#[test]
fn the_body_output_charges_once_when_rendered_and_again_when_echoed() {
    let template = "@capture(f) 123456789012345678 @endcapture{{ f() }}";
    for (output, succeeds) in [(40, true), (39, false)] {
        let env = builder(MemoryLoader::new())
            .closure_directive(
                "capture",
                "endcapture",
                REG,
                style("", "", ""),
                parse_header,
            )
            .unwrap()
            .options(Options {
                limits: Limits {
                    output,
                    ..Limits::default()
                },
                ..Options::default()
            })
            .build();
        assert_eq!(
            env.render_str(template, Default::default()).is_ok(),
            succeeds,
            "output limit {output}"
        );
    }
    // Each definition and each call charges one expansion unit; a loop of definitions
    // charges on every iteration.
    for (template, expansion, succeeds) in [
        ("@capture(a) x @endcapture", 1, true),
        ("@capture(a) x @endcapture", 0, false),
        ("@capture(a) x @endcapture{{ a() }}", 2, true),
        ("@capture(a) x @endcapture{{ a() }}", 1, false),
        (
            "@foreach (i in [1, 2])\n@capture(f) x @endcapture\n@endforeach{{ f() }}",
            2,
            false,
        ),
    ] {
        let env = builder(MemoryLoader::new())
            .options(Options {
                limits: Limits {
                    expansion,
                    ..Limits::default()
                },
                ..Options::default()
            })
            .build();
        assert_eq!(
            env.render_str(template, Default::default()).is_ok(),
            succeeds,
            "expansion limit {expansion}: {template:?}"
        );
    }
}

#[test]
fn a_body_error_keeps_its_frame_and_the_call_span() {
    let template = "@capture(f)\n    {{ boom() }}\n@endcapture\nA: {{ f() }}\n";
    let error = text(template).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Render, "{error}");
    let names: Vec<&str> = error
        .chain
        .iter()
        .map(|frame| frame.name.as_str())
        .collect();
    assert_eq!(names, ["@capture"], "{error}");
    let call = error.chain[0]
        .span
        .expect("the frame carries the call site");
    let rendered = error.span.expect("the error has a span");
    assert_eq!(
        &template[call.start as usize..call.end as usize],
        "f",
        "{error}"
    );
    assert_eq!(
        &template[rendered.start as usize..rendered.end as usize],
        "boom()",
        "{error}"
    );
}

#[test]
fn break_and_continue_cannot_leave_a_body() {
    let template = concat!(
        "@capture(f) @foreach (i in [1]) @break @endforeach @endcapture\n",
        "A: {{ f() }}\n"
    );
    assert!(text(template).is_ok());
    let error = text(
        "@capture(f) @if (true) @break @endif @endcapture\n@foreach (i in [1])\n    {{ f() }}\n@endforeach\n",
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Compile, "{error}");
    assert!(
        error
            .to_string()
            .contains("break or continue crosses a closure body"),
        "{error}"
    );
}

#[test]
fn a_plain_text_render_refuses_the_body() {
    let env = builder(MemoryLoader::new()).plain_text(true).build();
    let error = env
        .render_str(
            "@capture(f) x @endcapture\nA: {{ f() }}\n",
            Default::default(),
        )
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("a template closure cannot be called in a plain-text render"),
        "{error}"
    );
}

#[test]
fn a_closure_is_only_ever_called() {
    let env = Environment::builder(MemoryLoader::new())
        .helper(
            "debug_of",
            std::sync::Arc::new(|values: &[Value<'_>]| {
                Ok(Value::string(format!("{:?}", values[0])))
            }),
        )
        .closure_directive(
            "capture",
            "endcapture",
            REG,
            style(LEAD, TRAIL, SITE),
            parse_header,
        )
        .unwrap()
        .build();
    assert_eq!(
        env.render_str(
            "@capture(f) x @endcapture\nD: {{ debug_of(f) }}\n",
            Default::default()
        )
        .unwrap(),
        "D: Object(closure)\n"
    );
}

#[test]
fn closure_names_collide_with_every_other_directive_kind() {
    type Built = oxblade::error::Result<EnvironmentBuilder<MemoryLoader>>;
    let bare = || Environment::builder(MemoryLoader::new());
    let closure = |builder: EnvironmentBuilder<MemoryLoader>, open: &str, close: &str| {
        builder.closure_directive(open, close, REG, style("", "", ""), parse_header)
    };
    let region = |builder: EnvironmentBuilder<MemoryLoader>| {
        builder.region_fn(
            "part",
            "endpart",
            REG,
            |_: &mut oxblade::region::Region<'_, '_>| Ok(()),
        )
    };
    let collisions = [
        region(closure(bare(), "part", "endpart").unwrap()),
        closure(region(bare()).unwrap(), "part", "endpart"),
        closure(region(bare()).unwrap(), "box", "endpart"),
        closure(bare(), "badge", "endbadge")
            .unwrap()
            .directive("badge", "<x-badge/>"),
        bare()
            .directive("badge", "<x-badge/>")
            .unwrap()
            .closure_directive("badge", "endbadge", REG, style("", "", ""), parse_header),
        closure(bare(), "badge", "endbadge")
            .unwrap()
            .directive("endbadge", "x"),
        closure(
            bare().condition_helper("badge").unwrap(),
            "badge",
            "endbadge",
        ),
        closure(bare(), "same", "same"),
    ];
    let _: [Built; 8] = collisions;
    for result in collisions {
        let error = result.err().expect("the names collide");
        assert!(
            error.to_string().contains("cannot register")
                || error.to_string().contains("cannot close with its own name"),
            "{error}"
        );
    }
    // Registering the same pair again replaces it.
    let twice = closure(
        closure(bare(), "capture", "endcapture").unwrap(),
        "capture",
        "endcapture",
    )
    .unwrap()
    .build();
    assert_eq!(
        twice
            .render_str("@capture(f) x @endcapture{{ f() }}", Default::default())
            .unwrap(),
        "x "
    );
    // A pair that shares a name with another closure pair replaces that pair.
    let replaced = closure(
        closure(bare(), "first", "shared").unwrap(),
        "second",
        "shared",
    )
    .unwrap()
    .build();
    assert!(
        replaced
            .render_str("@first(f) x @shared{{ f() }}", Default::default())
            .is_err()
    );
    assert_eq!(
        replaced
            .render_str("@second(f) x @shared{{ f() }}", Default::default())
            .unwrap(),
        "x "
    );
}

#[test]
fn the_checker_knows_closure_blocks() {
    use oxblade::{
        ast::Template,
        check::{Checker, ComponentDefinition, DiagnosticKind, Resolver, Scope},
        closures::ClosureParser,
        loader::Source,
        shape::TypeRegistry,
        span::SourceMap,
    };

    struct ClosureResolver<'e>(&'e Environment<MemoryLoader>);

    impl Resolver for ClosureResolver<'_> {
        fn include(&self, _: &str) -> Option<&Template> {
            None
        }

        fn component(&self, _: &str) -> Option<ComponentDefinition<'_>> {
            None
        }

        fn closure_parser(&self, kind: &str) -> Option<&ClosureParser> {
            self.0.closure_parser(kind)
        }
    }

    let env = engine();
    let resolver = ClosureResolver(&env);
    let errors = |text: &str| {
        let mut sources = SourceMap::new();
        let parsed = env
            .parse_source(&Source::new("page", text), &mut sources)
            .unwrap();
        assert!(parsed.errors.is_empty(), "{text}: {:?}", parsed.errors);
        let types = TypeRegistry::default();
        let mut checker = Checker::new(&types, &sources, &resolver);
        env.configure_checker(&mut checker);
        let report = checker.check(&parsed.template, &Scope::new());
        report
            .diagnostics
            .iter()
            .filter(|issue| issue.kind == DiagnosticKind::Error)
            .map(|issue| format!("{}: {}", issue.code, issue.message))
            .collect::<Vec<_>>()
    };
    let readme = concat!(
        "@capture(hello, name, greeting = 'Hello')\n",
        "    {{ greeting }}, {{ name }}!\n",
        "@endcapture\n",
        "{{ hello('sky') }}\n",
    );
    // The body is checked once in the caller's scope, the target only after the block,
    // and a call for arity: extra arguments are allowed.
    assert!(errors(readme).is_empty(), "{:?}", errors(readme));
    assert_eq!(
        errors(&readme.replace("hello('sky')", "hello()")),
        ["argument-count: `closure` expects at least 1 arguments, received 0"]
    );
    assert!(
        errors(&readme.replace("hello('sky')", "hello('a', 'b', 'c')")).is_empty(),
        "{:?}",
        errors(&readme.replace("hello('sky')", "hello('a', 'b', 'c')"))
    );
    assert_eq!(
        errors("@capture(hello) x @endcapture\n{{ hello }}\n"),
        ["not-printable: template closure cannot be printed"]
    );
    assert_eq!(
        errors("@capture(hello, a, b) x @endcapture\n{{ hello(1) }}\n"),
        ["argument-count: `closure` expects at least 2 arguments, received 1"]
    );
    for (template, expected) in [
        ("{{ hello() }}\n@capture(hello) x @endcapture\n", "`hello`"),
        (
            "@capture(hello) {{ nope }} @endcapture\n{{ hello() }}\n",
            "`nope`",
        ),
        (
            "@capture(hello, a = nope) x @endcapture\n{{ hello() }}\n",
            "`nope`",
        ),
        (
            "@capture(hello) @section('s') x @endsection @endcapture\n{{ hello() }}\n",
            "@section cannot appear in a closure body",
        ),
        (
            "@capture() x @endcapture\n",
            "closure-opener: the target is missing",
        ),
    ] {
        let found = errors(template);
        assert!(
            found.iter().any(|issue| issue.contains(expected)),
            "{template:?}: {found:?}"
        );
    }
    // A literal default types its parameter.
    let typed = concat!(
        "@capture(hello, items = [1], n = 5)\n",
        "    @foreach (item in items){{ item }}@endforeach\n",
        "@endcapture\n",
        "{{ hello() }}\n"
    );
    assert!(errors(typed).is_empty(), "{:?}", errors(typed));
    // Trailing whitespace before `)` does not shift default expression spans.
    let padded = "@capture( hello, a = nope   ) x @endcapture\n{{ hello() }}\n";
    let found = errors(padded);
    assert!(
        found.iter().any(|issue| issue.contains("`nope`")),
        "{padded:?}: {found:?}"
    );
    // Passing a template closure directly as a collection callback checks arity.
    let direct = concat!(
        "@capture(row, n)<li>{{ n }}</li>@endcapture\n",
        "{{ [1, 2].map(row).join('|') }}\n"
    );
    assert!(errors(direct).is_empty(), "{:?}", errors(direct));
    let direct_arity = concat!(
        "@capture(pair, a, b, c){{ a }}{{ b }}{{ c }}@endcapture\n",
        "{{ [1, 2].map(pair).join('|') }}\n"
    );
    assert_eq!(
        errors(direct_arity),
        ["argument-count: `closure` expects at least 3 arguments, received 2"]
    );
    // Arguments in a closure call are checked only once (no duplicate diagnostics).
    let single_diag = "@capture(hello, a){{ a }}@endcapture\n{{ hello(missing_arg) }}\n";
    let found = errors(single_diag);
    assert_eq!(found.len(), 1, "{found:?}");
    // A closure defined inside `@if`, `@foreach`, or `@once` stays visible after the block.
    for block in [
        "@if (true)\n@capture(hello, x){{ x }}@endcapture\n@endif\n{{ hello(1) }}\n",
        "@foreach (i in [1])\n@capture(hello, x){{ x }}@endcapture\n@endforeach\n{{ hello(1) }}\n",
        "@once\n@capture(hello, x){{ x }}@endcapture\n@endonce\n{{ hello(1) }}\n",
    ] {
        assert!(errors(block).is_empty(), "{block:?}: {:?}", errors(block));
    }
    // `@break` inside a closure body inside an outer loop is flagged by the checker too.
    let break_err =
        "@foreach (i in [1])\n@capture(hello) @break @endcapture\n{{ hello() }}\n@endforeach\n";
    assert!(
        !errors(break_err).is_empty(),
        "expected checker error for @break inside closure body"
    );
    // Rebinding or unsetting a captured closure name is not resurrected by a later joined block.
    let rebound = concat!(
        "@capture(hello) x @endcapture\n",
        "@let(hello = 'plain')\n",
        "@if (true) ok @endif\n",
        "{{ hello }}\n"
    );
    assert!(errors(rebound).is_empty(), "{:?}", errors(rebound));
    // Namespaced closure directives (`@pkg::capture`) parse cleanly in the checker.
    let ns_env = Environment::builder(MemoryLoader::new())
        .closure_directive(
            "pkg::capture",
            "pkg::endcapture",
            REG,
            style("", "", ""),
            parse_header,
        )
        .unwrap()
        .build();
    let ns_resolver = ClosureResolver(&ns_env);
    let mut ns_sources = SourceMap::new();
    let ns_parsed = ns_env
        .parse_source(
            &Source::new(
                "page",
                "@pkg::capture(hello, name){{ name }}@pkg::endcapture\n{{ hello('sky') }}\n",
            ),
            &mut ns_sources,
        )
        .unwrap();
    assert!(ns_parsed.errors.is_empty(), "{:?}", ns_parsed.errors);
    let ns_types = TypeRegistry::default();
    let mut ns_checker = Checker::new(&ns_types, &ns_sources, &ns_resolver);
    ns_env.configure_checker(&mut ns_checker);
    let ns_report = ns_checker.check(&ns_parsed.template, &Scope::new());
    let ns_errors: Vec<_> = ns_report
        .diagnostics
        .iter()
        .filter(|issue| issue.kind == DiagnosticKind::Error)
        .map(|issue| format!("{}: {}", issue.code, issue.message))
        .collect();
    assert!(ns_errors.is_empty(), "{ns_errors:?}");
}

#[test]
fn direct_collection_callbacks_and_top_level_values_work() {
    assert_eq!(
        text(concat!(
            "@capture(row, n)<li>{{ n }}</li>@endcapture\n",
            "{{ [1, 2].map(row).join('|') }}\n"
        ))
        .unwrap(),
        format!(
            "&lt;li&gt;1&lt;/li&gt;{TRAIL}|{}\n",
            captured("&lt;li&gt;2&lt;/li&gt;")
        )
    );

    let env = builder(
        MemoryLoader::new()
            .view(
                "page",
                "@capture(greet)Hi {{ title }}@endcapture\nA: {{ greet() }}|@include('child')",
            )
            .view(
                "child",
                "@capture(child_greet){{ title ?? 'none' }}@endcapture\nB: {{ child_greet() }}",
            ),
    )
    .build();
    let mut top_level = ValueMap::new();
    top_level.insert("title".into(), Value::string("world"));
    let rendered = env
        .__adapter_render_layers_with_top_level(
            "page",
            [],
            top_level,
            &oxblade::engine::RequestContext::default(),
            None,
        )
        .unwrap();
    assert_eq!(
        rendered,
        format!("A: {}|B: {}", captured("Hi world"), captured("none"))
    );
}

#[test]
fn implicit_once_and_push_once_work_inside_closure_bodies_with_includes() {
    let env = builder(
        MemoryLoader::new()
            .view("part", "@once<p>part</p>@endonce")
            .view(
                "page",
                concat!(
                    "@capture(c)",
                    "@include('part')",
                    "@once<i>body</i>@endonce",
                    " @pushOnce('s')<script>x</script>@endPushOnce ",
                    "@endcapture\n",
                    "A: {{ c() }}{{ c() }}\n",
                    "S: @stack('s')\n"
                ),
            ),
    )
    .build();
    assert_eq!(
        env.render("page", Default::default()).unwrap(),
        format!(
            "A: {}{}\nS: <script>x</script>",
            captured("<p>part</p><i>body</i>  "),
            captured("  ")
        )
    );

    // Nested closures also carry their implicit-once source identity.
    assert_eq!(
        text(concat!(
            "@capture(outer)\n",
            "    @capture(inner)@once[once]@endonce @endcapture\n",
            "    {{ inner() }}{{ inner() }}\n",
            "@endcapture\n",
            "A: {{ outer() }}{{ outer() }}\n"
        ))
        .unwrap(),
        format!(
            "A: {}{}\n",
            captured(&format!(
                "\n    {SITE}\n    {}{}\n",
                captured("[once] "),
                captured(" ")
            )),
            captured(&format!(
                "\n    {SITE}\n    {}{}\n",
                captured(" "),
                captured(" ")
            ))
        )
    );
}

#[test]
fn marked_renders_replay_markers_from_closure_bodies_and_strip_in_clean_paths() {
    use oxblade::{
        engine::{__adapter_finalize_response, RenderBudget, RequestContext},
        extend::{
            MountSelection, StructuralFrameState, StructuralInstrumentation, StructuralRender,
        },
    };

    const OPEN: &str = "<!--[if BLOCK]><![endif]-->";
    const CLOSE: &str = "<!--[if ENDBLOCK]><![endif]-->";

    let reg = StructuralInstrumentation::new(Registration::new("test.closure.markers", "1"))
        .markers(OPEN, CLOSE)
        .smart_keys(
            MountSelection::default()
                .directive("mount")
                .observe_attribute("wire:key"),
        );
    let shared = Environment::builder(MemoryLoader::new())
        .closure_directive(
            "capture",
            "endcapture",
            REG,
            style("", "", ""),
            parse_header,
        )
        .unwrap()
        .structural_instrumentation(reg)
        .unwrap();
    let env = Environment::builder(MemoryLoader::new().view(
        "page",
        concat!(
            "@capture(card, active, items)",
            "@if(active)<b>@foreach(item in items)<span>{{ item }}</span>@endforeach</b>@endif\n",
            "@endcapture\n",
            "@foreach(x in [1])<div wire:key=\"k-{{ x }}\">{{ card(true, ['a', 'b']) }}|{{ str::upper(card(true, ['a'])) }}</div>@endforeach"
        ),
    ))
    .with_registrations_from(&shared)
    .build();

    let clean = env.render("page", Default::default()).unwrap();
    assert_eq!(
        clean,
        "<div wire:key=\"k-1\"><b><span>a</span><span>b</span></b>|&lt;B&gt;&lt;SPAN&gt;A&lt;/SPAN&gt;&lt;/B&gt;</div>"
    );

    let request = RequestContext {
        budget: Some(
            RenderBudget::new(Limits::default()).with_extension(
                StructuralRender::new()
                    .markers(true)
                    .frames(true)
                    .frame_state(StructuralFrameState::new()),
            ),
        ),
        ..RequestContext::default()
    };
    let prepared = env
        .__adapter_prepare_response("page", [], &request, None)
        .unwrap();
    let marked =
        String::from_utf8(__adapter_finalize_response(prepared).into_response_bytes()).unwrap();
    assert_eq!(
        marked,
        format!(
            "{OPEN}<div wire:key=\"k-1\">{OPEN}<b>{OPEN}<span>a</span><span>b</span>{CLOSE}</b>{CLOSE}|&lt;B&gt;&lt;SPAN&gt;A&lt;/SPAN&gt;&lt;/B&gt;</div>{CLOSE}"
        )
    );
    assert_eq!(marked.replace(OPEN, "").replace(CLOSE, ""), clean);
}

#[test]
fn implicit_once_works_in_entry_views_closures_and_nested_regions() {
    let env = builder(
        MemoryLoader::new()
            .view("top_once", "@once<p>top</p>@endonce\n")
            .view(
                "closure_once",
                "@capture(c)@once<i>once</i>@endonce @endcapture\n{{ c() }}{{ c() }}\n",
            )
            .view(
                "region_in_closure",
                "@capture(c)\n@box\n@once<b>r</b>@endonce\n@endbox\n@endcapture\n{{ c() }}{{ c() }}\n",
            ),
    )
    .region_fn(
        "box",
        "endbox",
        REG,
        |region: &mut oxblade::region::Region<'_, '_>| {
            let body = region.render_body(Default::default(), |_| Ok(()))?;
            region.out().raw(body.html().as_str())
        },
    )
    .unwrap()
    .build();

    // Even a view without `@capture` succeeds with implicit `@once` when closures are registered.
    assert_eq!(
        env.render("top_once", Default::default()).unwrap(),
        "<p>top</p>"
    );
    // A closure in the entry view works without any preceding `@include`.
    assert_eq!(
        env.render("closure_once", Default::default()).unwrap(),
        format!("<i>once</i> {TRAIL}{}\n", captured(" "))
    );
    // A region nested inside a closure body inherits `stack_source` for implicit `@once`.
    assert_eq!(
        env.render("region_in_closure", Default::default()).unwrap(),
        format!("<b>r</b>{TRAIL}{}\n", captured("\n"))
    );
}

#[test]
fn read_only_layout_fallback_render_sections_and_expression_calls_keep_host() {
    let env = builder(
        MemoryLoader::new()
            .view(
                "layout",
                "@capture(wrap, s)[{{ s }}]@endcapture\n{{ wrap('L') }}|@yield('content')",
            )
            .view(
                "child",
                "@extends('layout')\n@section('content')hi @endsection\n",
            )
            .view(
                "sec",
                "@capture(wrap, s)[{{ s }}]@endcapture\n@section('a'){{ wrap('S') }}@endsection\n",
            ),
    )
    .build();

    assert_eq!(
        env.render("child", Default::default()).unwrap(),
        format!("[L]{TRAIL}|hi ")
    );
    let sections = env.render_sections("sec", Default::default()).unwrap();
    assert_eq!(
        sections.get("a").map(String::as_str),
        Some(captured("[S]").as_str())
    );

    // Direct expression-closure call and `retain` forward the closure host.
    assert_eq!(
        text(concat!(
            "@capture(hello, name){{ name }}@endcapture\n",
            "@let(f = |x| hello(x))\n",
            "A: {{ f('sky') }}|B: {{ (|x| hello(x))('sea') }}\n",
            "@code\n",
            "    let mut items = ['a', '', 'b'];\n",
            "    items.retain(|x| !x.is_empty() && !str::trim(hello(x)).is_empty());\n",
            "@endcode\n",
            "C: {{ items.join(',') }}\n"
        ))
        .unwrap(),
        format!("A: {}|B: {}\nC: a,b\n", captured("sky"), captured("sea"))
    );
}

#[test]
fn shadowing_nested_closures_and_component_props_work() {
    // Defining a closure inside a block shadows a local `@let` of the same name.
    assert_eq!(
        text(concat!(
            "@if (true)\n",
            "    @let(f = 1)\n",
            "    @capture(f) ok @endcapture\n",
            "    A: {{ f() }}\n",
            "@endif\n",
            "B: {{ f() }}\n"
        ))
        .unwrap(),
        format!("A: {}\nB: {}\n", captured(" ok "), captured(" ok "))
    );
    // Nested `@capture` inside a closure defined inside `@if` shadows captured outer locals.
    assert_eq!(
        text(concat!(
            "@if (true)\n",
            "    @let(inner = 42)\n",
            "    @capture(outer)\n",
            "        @capture(inner) nested @endcapture\n",
            "        {{ inner() }}\n",
            "    @endcapture\n",
            "@endif\n",
            "A: {{ outer() }}\n"
        ))
        .unwrap(),
        format!(
            "A: {}\n",
            captured(&format!(
                "\n        {SITE}\n        {}\n    ",
                captured(" nested ")
            ))
        )
    );
    // Passing a template closure via `:prop` and `:$prop` into a component works.
    let env = builder(MemoryLoader::new().view(
        "components.card",
        "@props(render)\n<section>{{ render('sky') }}</section>",
    ))
    .build();
    assert_eq!(
        env.render_str(
            "@capture(render, who)Hi {{ who }}@endcapture\n<x-card :render=\"render\" />|<x-card :$render />",
            Default::default()
        )
        .unwrap(),
        format!(
            "<section>{}</section>|<section>{}</section>",
            captured("Hi sky"),
            captured("Hi sky")
        )
    );
}

#[test]
fn cross_render_closure_smuggling_is_rejected_and_bounds_are_checked() {
    // Use a custom host Object<'a> (local lifetime) that captures the TemplateClosure
    // in render 1 and replays it in render 2 on the same environment.
    #[derive(Debug)]
    struct Stash<'a>(std::rc::Rc<std::cell::RefCell<Option<Value<'a>>>>);
    impl<'a> oxblade::value::Object<'a> for Stash<'a> {
        fn type_name(&self) -> &'static str {
            "stash"
        }
        fn method(
            &self,
            name: &str,
            args: Vec<oxblade::value::Arg<'a, '_>>,
        ) -> Option<oxblade::error::Result<Value<'a>>> {
            match name {
                "put" => {
                    if let [oxblade::value::Arg::Value(v)] = args.as_slice() {
                        *self.0.borrow_mut() = Some(v.clone());
                    }
                    Some(Ok(Value::Null))
                }
                "get" => Some(Ok(self.0.borrow().clone().unwrap_or(Value::Null))),
                _ => None,
            }
        }
    }

    let env = engine();
    let cell: std::rc::Rc<std::cell::RefCell<Option<Value<'_>>>> = Default::default();
    let mut d1 = ValueMap::new();
    d1.insert("stash".into(), Value::object(Stash(cell.clone())));
    env.render_str(
        "@capture(secret) ok @endcapture\n@let(list = [secret])\n{{ stash.put(list) }}",
        d1,
    )
    .unwrap();

    let mut d2 = ValueMap::new();
    d2.insert("stash".into(), Value::object(Stash(cell.clone())));
    let error = env.render_str("{{ stash.get()[0]() }}", d2).unwrap_err();
    assert!(
        error.to_string().contains("called outside its render"),
        "{error}"
    );

    // A parser returning an out-of-bounds default range produces a clean compile error, never panics.
    let bad_env = Environment::builder(MemoryLoader::new())
        .closure_directive("badcap", "endbadcap", REG, style("", "", ""), |_| {
            Ok(ClosureHeader {
                target: "f".into(),
                target_offset: 0,
                parameters: vec![ClosureParameter {
                    name: "x".into(),
                    offset: 0,
                    default: Some(0..999),
                }],
            })
        })
        .unwrap()
        .build();
    let error = bad_env
        .render_str("@badcap(f) ok @endbadcap", Default::default())
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Compile, "{error}");
    assert!(error.to_string().contains("outside the opener"), "{error}");

    // Snapshot & closure definition work is metered against the work budget.
    let metered = builder(MemoryLoader::new().view(
        "metered",
        "@foreach(i in [1,2,3,4,5,6,7,8,9,10])@capture(f, x) ok @endcapture\n@endforeach{{ f(1) }}",
    ))
    .build();
    let request = oxblade::engine::RequestContext {
        budget: Some(oxblade::engine::RenderBudget::new(Limits::default()).with_work_limit(50)),
        ..oxblade::engine::RequestContext::default()
    };
    let error = metered
        .render_layers("metered", [], &request, None)
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");

    // Mutating a captured mutable binding inside a closure body meters shared-map copies.
    let mut bindings = String::new();
    for i in 0..40 {
        bindings.push_str(&format!("@let(v{i} = {i})\n"));
    }
    let mutate_template = format!(
        "{bindings}@let(mut x = 0)\n@capture(f)@code x = 1; @endcode{{{{ x }}}}@endcapture\n{{{{ f() }}}}{{{{ f() }}}}\n"
    );
    let mutate_env = builder(MemoryLoader::new().view("mutate", mutate_template)).build();
    let tight_work = oxblade::engine::RequestContext {
        budget: Some(oxblade::engine::RenderBudget::new(Limits::default()).with_work_limit(180)),
        ..oxblade::engine::RequestContext::default()
    };
    let error = mutate_env
        .render_layers("mutate", [], &tight_work, None)
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");

    // `render_each` clears synthetic closure RenderState stacks/@once between top-level items.
    let each_env =
        builder(MemoryLoader::new().view("row", "@once<i>{{ item }}</i>@endonce")).build();
    let items = Value::List(vec![Value::string("a"), Value::string("b")]);
    assert_eq!(
        each_env.render_each("row", items, "item", None).unwrap(),
        "<i>a</i><i>b</i>"
    );
}
