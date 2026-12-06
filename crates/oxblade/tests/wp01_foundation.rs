#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use oxblade::{
    ast::{
        BinaryOp, ComponentAttrKind, ConditionKind, DirectiveName as D, Expr, ExprKind, Node,
        NodeKind, StmtKind,
    },
    error::ErrorKind,
    lexer::{DirectiveTable, Lexed, Mode, TokenKind, lex},
    parser::{Parsed, parse},
    span::{FileId, SourceMap, Span},
    syntax::{parse_expression, parse_statement, parse_statements},
};

const FILE: FileId = FileId(7);

fn tokens(source: &str) -> Lexed {
    lex(FILE, source, &DirectiveTable::new(), Mode::Template)
}

fn tree(source: &str) -> Parsed {
    parse(FILE, source, &DirectiveTable::new())
}

fn kinds(source: &str) -> Vec<NodeKind> {
    let parsed = tree(source);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    parsed
        .template
        .nodes
        .into_iter()
        .map(|node| node.kind)
        .collect()
}

fn literal_text(nodes: &[Node]) -> String {
    nodes
        .iter()
        .filter_map(|node| {
            if let NodeKind::Text(text) = &node.kind {
                Some(text.as_str())
            } else {
                None
            }
        })
        .collect()
}

fn span(source: &str) -> Span {
    Span::new(FILE, 0, u32::try_from(source.len()).unwrap())
}

#[test]
fn locations_use_byte_offsets_and_display_columns() {
    let mut map = SourceMap::new();
    let id = map.add("test.blade.html", "é\r\nαb\rz\n").unwrap();
    let location = |offset| map.location(Span::new(id, offset, offset)).unwrap();
    assert_eq!((location(2).line, location(2).column), (1, 2));
    assert_eq!((location(6).line, location(6).column), (2, 2));
    assert_eq!((location(8).line, location(8).column), (3, 1));
    assert_eq!((location(10).line, location(10).column), (4, 1));
    assert_eq!(location(10).name, "test.blade.html");
    assert!(map.location(Span::new(id, 1, 1)).is_none());
}

#[test]
fn w1_literal_source_is_byte_exact() {
    let source = " \tα <i> ok </i> \r\n";
    assert_eq!(kinds(source), vec![NodeKind::Text(source.to_owned())]);
}

#[test]
fn w2_only_whole_tag_directives_consume_one_adjacent_newline() {
    for newline in ["\r\n", "\r", "\n"] {
        let source = format!("  @csrf{newline}{newline}@json(x){newline}@include('v'){newline}");
        let lexed = tokens(&source);
        assert!(lexed.errors.is_empty());
        assert_eq!(
            lexed
                .tokens
                .iter()
                .filter(|token| token.consumes_newline)
                .count(),
            3
        );
        assert_eq!(
            literal_text(&tree(&source).template.nodes),
            format!("  {newline}")
        );
    }
    let lexed = tokens("@class([])\n@style([])\n@extends('base')\n@extendsFirst(['a'])\n");
    assert!(lexed.tokens.iter().all(|token| !token.consumes_newline));
    assert_eq!(literal_text(&tree("@csrf \n").template.nodes), " \n");
}

#[test]
fn w3_echoes_keep_crlf_and_respect_nested_delimiters() {
    let source = "{{ if x { '}}' } else { { key: 'x' }.key } }}\r\n{!!!!!}\r\n{{{ name }}}\r\n";
    let lexed = tokens(source);
    assert!(lexed.errors.is_empty());
    assert_eq!(
        lexed
            .tokens
            .iter()
            .filter(|token| matches!(token.kind, TokenKind::Echo(..)))
            .count(),
        3
    );
    assert_eq!(
        lexed
            .tokens
            .iter()
            .filter(|token| matches!(token.kind, TokenKind::Text))
            .map(|token| token.span.slice(source).unwrap())
            .collect::<String>(),
        "\r\n\r\n\r\n"
    );
}

#[test]
fn w4_comments_keep_the_following_newline() {
    let source = "A{{-- @if(false)<x-foo> --}}\r\nB";
    let lexed = tokens(source);
    assert!(matches!(lexed.tokens[1].kind, TokenKind::Comment));
    assert!(!lexed.tokens[1].consumes_newline);
    assert_eq!(literal_text(&tree(source).template.nodes), "A\r\nB");
    let adjacent = "@csrf{{-- removed first --}}\r\nB";
    assert_eq!(
        literal_text(&tree(adjacent).template.nodes),
        "B",
        "{:?}",
        tokens(adjacent)
    );
}

#[test]
fn w5_component_close_and_self_close_consume_one_newline() {
    let source = "<x:chip>\r\nA</x-chip>\r\n<x-chip />\r\n\r\n";
    let lexed = tokens(source);
    assert_eq!(
        lexed
            .tokens
            .iter()
            .filter(|token| token.consumes_newline)
            .count(),
        2
    );
    let parsed = tree(source);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    assert_eq!(literal_text(&parsed.template.nodes), "\r\n");
    let NodeKind::Component(component) = &parsed.template.nodes[0].kind else {
        panic!("expected component")
    };
    assert_eq!(literal_text(&component.body), "\r\nA");
}

#[test]
fn w6_slot_edges_are_preserved_for_runtime_trim() {
    let parsed = tree("<x-a> \t\r\n\u{a0}{{ text }}\0\u{b} </x-a>");
    assert!(parsed.errors.is_empty());
    let NodeKind::Component(component) = &parsed.template.nodes[0].kind else {
        panic!("expected component")
    };
    assert_eq!(literal_text(&component.body), " \t\r\n\u{a0}\0\u{b} ");
}

#[test]
fn w7_ascii_boundary_unknown_and_escaped_directives_with_phase_order() {
    let source = "x@endif _@if(x) mail@example.com @click.prevent @@if ('x')\n é@if (x)\n@endif";
    let lexed = tokens(source);
    assert_eq!(
        lexed
            .tokens
            .iter()
            .filter(|token| matches!(token.kind, TokenKind::Directive(..)))
            .count(),
        2
    );
    assert!(literal_text(&tree(source).template.nodes).contains("@if('x')\n"));
    let source = "@verbatim {{-- <x-b>{{ x }} --}} @endverbatim @php\n{{-- <x-c> --}}\n@endphp\n{{-- <x-d> --}}";
    let lexed = tokens(source);
    let significant: Vec<_> = lexed
        .tokens
        .into_iter()
        .filter(|token| token.kind != TokenKind::Text)
        .map(|token| token.kind)
        .collect();
    assert!(matches!(
        &significant[..],
        [
            TokenKind::Verbatim(_),
            TokenKind::Php(_),
            TokenKind::Comment
        ]
    ));
}

#[test]
fn w8_final_literal_newline_is_preserved() {
    assert_eq!(literal_text(&tree("x\n").template.nodes), "x\n");
    assert_eq!(literal_text(&tree("@csrf\n\n").template.nodes), "\n");
}

#[test]
fn w9_lexer_keeps_leading_output_for_view_boundary_trim() {
    let parsed = tree("{{-- note --}}\n \t{{ leading }}\nB");
    assert!(parsed.errors.is_empty());
    assert!(matches!(&parsed.template.nodes[0].kind, NodeKind::Comment));
    assert_eq!(literal_text(&parsed.template.nodes), "\n \t\nB");
}

#[test]
fn w10_mixed_case_ignored_groups_and_trailing_spaces() {
    let source = "@IF(x)\n@ELSE (unparsed(')'))\n@EnDiF \n@PushOnce('s')\n@endPushOnce\n";
    let lexed = tokens(source);
    assert!(lexed.errors.is_empty());
    let ends = lexed
        .tokens
        .iter()
        .filter_map(|token| {
            if let TokenKind::Directive(name, args) = &token.kind {
                Some((name.clone(), *args, token.consumes_newline))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(
        ends[1].1.and_then(|span| span.slice(source)),
        Some("unparsed(')')")
    );
    assert_eq!(ends[2], (D::Endif, None, false));
    assert_eq!(ends[4], (D::Endpushonce, None, true));
    assert!(tree(source).errors.is_empty());
}

#[test]
fn w11_slot_tag_spaces_and_close_newline() {
    let parsed = tree("<x-card>A<x-slot:title>X</x-slot:title>\n.B</x-card>");
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let NodeKind::Component(component) = &parsed.template.nodes[0].kind else {
        panic!("expected component")
    };
    assert_eq!(literal_text(&component.body), "A .B");
    let NodeKind::Slot(slot) = &component.body[2].kind else {
        panic!("expected slot")
    };
    assert_eq!(slot.name.as_deref(), Some("title"));
    assert_eq!(literal_text(&slot.body), " X ");
}

#[test]
fn w12_switch_prefix_is_discarded_and_raw_regions_keep_following_newline() {
    let source = "@switch(x)\nIGNORE {{ unused }}\n@case(1)\nA\n@break\n@default\nB\n@endswitch\n@verbatim {{ literal }} @endverbatim\n@@if\n";
    let parsed = tree(source);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let NodeKind::Switch { arms, .. } = &parsed.template.nodes[0].kind else {
        panic!("expected switch")
    };
    assert_eq!(literal_text(&arms[0].body), "A\n");
    assert_eq!(
        literal_text(&parsed.template.nodes),
        " {{ literal }} \n@if\n"
    );
    let parsed = tree("\n\n@extends('base')\nA");
    assert_eq!(literal_text(&parsed.template.nodes), "\n\n\nA");
}

#[test]
fn lossless_tokens_cover_native_php_and_every_source_byte() {
    let source = "é@@if (x)\r\n@{{ javascript }}<x:c\n :count=\"$n > 0\" />\n{{-- note --}}\n<?= '?>' ?>\n@php\n$x = 1;\n@endphp\n{{ '}}' }}";
    let lexed = lex(FILE, source, &DirectiveTable::new(), Mode::Lossless);
    assert!(lexed.errors.is_empty(), "{:?}", lexed.errors);
    let mut cursor = 0;
    for token in &lexed.tokens {
        assert_eq!(token.span.start, cursor);
        assert!(token.span.slice(source).is_some());
        cursor = token.span.end;
    }
    assert_eq!(cursor as usize, source.len());
    assert!(
        lexed
            .tokens
            .iter()
            .any(|token| matches!(token.kind, TokenKind::RawPhp(_)))
    );
    assert!(
        lexed
            .tokens
            .iter()
            .any(|token| matches!(token.kind, TokenKind::Php(_)))
    );
    assert!(lexed.tokens.iter().any(
        |token| matches!(token.kind, TokenKind::Echo(_, body) if body.slice(source) == Some(" '"))
    ));
}

#[test]
fn all_component_attribute_forms_parse_with_exact_ranges() {
    let source = r#"<x:pkg::widget
      title="hello {{ format("x > {}", n) }}" :disabled="n > 0" :$user
      ::class="{ open: true }" checked {{ attributes }}
      @class (['visible' => n > 0]) @style(['display: none' => !enabled])
    />"#;
    let parsed = tree(source);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let NodeKind::Component(component) = &parsed.template.nodes[0].kind else {
        panic!("expected component")
    };
    assert_eq!(component.name, "pkg::widget");
    let attrs = &component.attributes;
    assert!(matches!(&attrs[0].kind, ComponentAttrKind::Literal { parts, .. } if parts.len() == 2));
    assert!(matches!(&attrs[1].kind, ComponentAttrKind::Bound { .. }));
    assert!(matches!(&attrs[2].kind, ComponentAttrKind::Shorthand(name) if name == "user"));
    assert!(matches!(&attrs[3].kind, ComponentAttrKind::Escaped { name, .. } if name == ":class"));
    assert!(matches!(&attrs[4].kind, ComponentAttrKind::Bare(name) if name == "checked"));
    assert!(matches!(&attrs[5].kind, ComponentAttrKind::Spread(_)));
    assert!(matches!(&attrs[6].kind, ComponentAttrKind::Class(_)));
    assert!(matches!(&attrs[7].kind, ComponentAttrKind::Style(_)));
    assert_eq!(
        attrs[6].span.slice(source),
        Some("@class (['visible' => n > 0])")
    );
}

#[test]
fn nested_syntax_recovers_at_branch_and_component_boundaries() {
    let source = "<x-card>@if(1 +){{ . }} @foreach(item xs)X</x-card>{{ ok }} @endforeach";
    let parsed = tree(source);
    let ranges: Vec<_> = parsed
        .errors
        .iter()
        .map(|err| (err.kind, err.span.unwrap()))
        .collect();
    let locate = |needle: &str| source.find(needle).unwrap() as u32;
    let end = locate("</x-card>");
    let item = locate("xs");
    let echo = locate(".");
    let missing = locate("){{");
    let last = locate("@endforeach");
    assert_eq!(
        ranges,
        vec![
            (ErrorKind::Syntax, Span::new(FILE, missing, missing)),
            (ErrorKind::Syntax, Span::new(FILE, echo, echo + 1)),
            (ErrorKind::Syntax, Span::new(FILE, item, item + 2)),
            (ErrorKind::Parse, Span::new(FILE, end, end + 9)),
            (ErrorKind::Parse, Span::new(FILE, end, end + 9)),
            (ErrorKind::Parse, Span::new(FILE, last, last + 11)),
        ]
    );
    assert!(matches!(parsed.template.nodes[1].kind, NodeKind::Echo(..)));
}

#[test]
fn expr_precedence_associativity_and_disambiguation() {
    let expr = |source| parse_expression(source, span(source)).unwrap();
    let ExprKind::Binary {
        op: BinaryOp::Coalesce,
        left,
        right,
    } = expr("a || b ?? c ?? d").kind
    else {
        panic!("expected coalesce")
    };
    assert!(matches!(
        left.kind,
        ExprKind::Binary {
            op: BinaryOp::Or,
            ..
        }
    ));
    assert!(matches!(
        right.kind,
        ExprKind::Binary {
            op: BinaryOp::Coalesce,
            ..
        }
    ));
    let ExprKind::Binary {
        op: BinaryOp::Add,
        left,
        right,
    } = expr("-a as i64 + x * 2").kind
    else {
        panic!("expected sum")
    };
    assert!(
        matches!(left.kind, ExprKind::Cast { value, .. } if matches!(value.kind, ExprKind::Unary { .. }))
    );
    assert!(matches!(
        right.kind,
        ExprKind::Binary {
            op: BinaryOp::Mul,
            ..
        }
    ));
    let source = "a < b <= c";
    assert_eq!(
        parse_expression(source, span(source)).unwrap_err().span,
        Some(Span::new(FILE, 6, 8))
    );
    assert!(matches!(
        expr("x?.[0]?.parse::<i64>()?").kind,
        ExprKind::Try(_)
    ));
    assert!(
        matches!(expr("{type: 'button', for: id, [key]: data, name}").kind, ExprKind::Map(entries) if entries.len() == 4)
    );
    assert!(matches!(
        expr("(1..=4).step_by(2)").kind,
        ExprKind::Method { .. }
    ));
}

#[test]
fn code_supports_loop_blocks_and_mutation() {
    let source = "let mut values = [1, 2]; for (k, v) in rows { values[k] += v; } while active { if item { break; } else { continue; } }";
    let statements = parse_statements(source, span(source)).unwrap();
    assert!(matches!(
        &statements[0].kind,
        StmtKind::Let { mutable: true, .. }
    ));
    assert!(
        matches!(&statements[1].kind, StmtKind::For { body, .. } if matches!(body.statements[0].kind, StmtKind::Assign { .. }))
    );
    assert!(matches!(&statements[2].kind, StmtKind::While { body, .. } if body.tail.is_some()));
    let source = "values[0] *= 2";
    assert!(matches!(
        parse_statement(source, span(source)).unwrap().kind,
        StmtKind::Assign { .. }
    ));
}

#[test]
fn snapshots_capture_control_flow_and_component_slots() {
    let mut table = DirectiveTable::new();
    table.register_condition("weekend");
    table.register_directive("money", false);
    let source = "@unlessweekend(day)\n@money(rate)\n@elseweekend('Sun')\n<x-pill :$name><x-slot:icon>!</x-slot></x-pill>\n@else (ignore me)\n@for ((k, v) in rows){{ k }}@endfor\n@endweekend";
    let parsed = parse(FILE, source, &table);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let NodeKind::Conditional(branches) = &parsed.template.nodes[0].kind else {
        panic!("expected conditional")
    };
    assert!(matches!(
        branches[0].test.as_ref().map(|test| &test.kind),
        Some(ConditionKind::Custom { negated: true, .. })
    ));
    assert!(matches!(
        branches[1].test.as_ref().map(|test| &test.kind),
        Some(ConditionKind::Custom { negated: false, .. })
    ));
    insta::with_settings!({snapshot_path => "wp01_snapshots"}, {
        insta::assert_debug_snapshot!("template", parsed.template);
    });
}

#[test]
fn snapshot_captures_match_guards_and_closure_blocks() {
    let source = "values.map(|[a, b]| { let n = a + b; match n { 1 | 2 if ready => 'few', _ => if n > 2 { 'more' } else { 'none' } } })";
    let parsed: Expr = parse_expression(source, span(source)).unwrap();
    insta::with_settings!({snapshot_path => "wp01_snapshots"}, {
        insta::assert_debug_snapshot!("expression", parsed);
    });
}

#[test]
fn code_diagnostics_recover_inside_nested_blocks() {
    let source = "@code\nlet a = ;\nif active { let b = ; let c = 1; }\nlet d = ;\nlet ok = 2;\n@endcode\n{{ ok }}";
    let parsed = tree(source);
    let diagnostics: Vec<_> = parsed
        .errors
        .iter()
        .map(|error| error.span.unwrap())
        .collect();
    let expected: Vec<_> = source
        .match_indices("= ;")
        .map(|(i, _)| {
            let start = (i + 2) as u32;
            Span::new(FILE, start, start + 1)
        })
        .collect();
    assert_eq!(diagnostics, expected);
    let NodeKind::Code(statements) = &parsed.template.nodes[0].kind else {
        panic!("expected code block")
    };
    assert_eq!(statements.len(), 2);
    assert!(matches!(parsed.template.nodes[1].kind, NodeKind::Echo(..)));
}

#[test]
fn directive_inventory_covers_capture_and_request_forms() {
    let source = "
@empty(x) E @endempty
@isset(a, b) I @endisset
@auth('staff') A @elseAuth('web') B @endAuth
@guest('staff') A @elseGuest('web') B @endGuest
@can('edit', doc) A @elseCan('view', doc) B @endcan
@cannot('edit') A @elseCannot('view') B @endcannot
@canany(['edit']) A @elseCanAny(['view']) B @endcanany
@env(['dev']) A @endEnv
@production A @endProduction
@session('one') A @endsession
@context('two') A @endcontext
@error('field', 'bag') A @endError
@hasSection('footer') A @endif
@sectionMissing('footer') B @endif
@hasstack('assets') A @endif
@extendsFirst(['a', 'b'], { title })
@section('name') A @Show
@section('name') A @Append
@section('name') A @Overwrite
@section('name') A @Stop
@prependOnce('s') A @endPrependOnce
@pushIf(ready, 'a') A @elsePushIf(waiting, 'b') B @elsePush('c') C @endPushIf
@componentFirst(['a', 'b'], { title }) @slot('name') A @endslot @endComponentFirst
@includeIsolated('a', { title })
@lang({ name }) Hello :name @endlang
@lang('welcome', { name })
@vite(['app.js'])
@viteReactRefresh
@use(crate::helpers::{numbers as n, dates})
@inject(service: crate::Services)
@aware(tone: String = 'blue')
@unset(x)
";
    let parsed = tree(source);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
}

#[test]
fn deeply_nested_input_returns_diagnostics() {
    let source = format!("{}x{}", "(".repeat(200), ")".repeat(200));
    let err = parse_expression(&source, span(&source)).unwrap_err();
    assert_eq!(err.message, "syntax nesting limit exceeded");
    assert_eq!(err.kind, oxblade::error::ErrorKind::Syntax);
    assert_eq!(err.limit_kind(), None);

    let source = format!("{}X{}", "@if(ok) ".repeat(200), " @endif".repeat(200));
    let parsed = tree(&source);
    let error = parsed
        .errors
        .iter()
        .find(|error| error.message == "template nesting limit exceeded")
        .unwrap();
    assert_eq!(error.kind, oxblade::error::ErrorKind::Parse);
    assert_eq!(error.limit_kind(), None);
}
