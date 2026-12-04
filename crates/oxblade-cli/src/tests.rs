use std::fmt::Write;

use super::*;

const EXAMPLES: &str = include_str!("../../../docs/EXAMPLES.md");

#[test]
fn example_snapshots() {
    let mut snapshot = String::new();
    let mut comparisons = String::new();
    let mut examples = 0;
    let mut fragments = 0;
    let mut exact_examples = 0;
    let mut exact_fragments = 0;
    for section in EXAMPLES.split("\n### ").skip(1) {
        let heading = section.lines().next().unwrap();
        let chapter = section.split("\n## ").next().unwrap();
        let blocks = chapter
            .split("```blade\n")
            .skip(1)
            .map(|block| block.split_once("```").unwrap().0)
            .collect::<Vec<_>>();
        let mut pairs = Vec::new();
        // The first block in each section is PHP; its oxblade counterpart
        // follows the related component sources, if the example includes any.
        let components = chapter.matches(", in PHP:").count();
        let counterpart = 1 + components * 2;
        pairs.push((blocks[0], blocks[counterpart]));
        for component in 0..components {
            let i = component * 2 + 1;
            pairs.push((blocks[i], blocks[i + 1]));
        }
        if heading == "A class component" {
            pairs.push((blocks[2], blocks[3]));
        }
        if heading == "Stacks, @once and @pushOnce" {
            pairs.push((blocks[2], blocks[2]));
        }
        examples += 1;
        let mut exact = true;
        for (i, (php, expected)) in pairs.into_iter().enumerate() {
            fragments += 1;
            let file = format!("example-{examples:02}-{i}.blade.php");
            let (generated, report, _) = migration::migrate(php, &file, &Config::default());
            writeln!(snapshot, "=== {examples:02}.{i} {heading} ===\n{generated}").unwrap();
            if generated == expected {
                exact_fragments += 1;
            } else {
                exact = false;
                writeln!(comparisons, "{examples:02}.{i} {heading}\nEXPECTED\n{expected}GENERATED ({} TODOs)\n{generated}", report.pending).unwrap();
            }
        }
        exact_examples += usize::from(exact);
    }
    assert_eq!(examples, 63);
    assert_eq!(fragments, 75);
    insta::assert_snapshot!("examples", snapshot);
    insta::assert_snapshot!(
        "example_comparison",
        format!(
            "{exact_examples}/{examples} complete examples exactly match\n{exact_fragments}/{fragments} Blade fragments exactly match\n\n{comparisons}"
        )
    );
}

#[test]
fn mappings_and_types_control_conversion() {
    let config = toml::from_str::<Config>(
        r#"
[helpers]
'\App\Icons::tint' = 'icon_tint'
[classes]
'App\Rates' = 'crate::services::Rates'
[shared]
'request()->routeIs' = 'route_is'
'auth()->user()' = 'user'
[types]
'is_ready' = 'bool'
'total' = 'int'
'fee' = 'float'
"#,
    )
    .unwrap();
    let input = r#"@inject('rates', \App\Rates::class)
@if($isReady && $total)
{{ \App\Icons::tint($camelName) }} {{ $fee / 10 }} {{ auth()->user()->name }}
@endif
@if(request()->routeIs('a.*')){{ route('a.show') }}@endif
"#;
    let (output, file, _) = migration::migrate(input, "config.blade.php", &config);
    assert_eq!(file.pending, 0);
    assert!(
        output.contains("@inject(rates: crate::services::Rates)"),
        "{output}"
    );
    assert!(output.contains("@if(is_ready && total != 0)"), "{output}");
    assert!(output.contains("icon_tint(camel_name)"), "{output}");
    assert!(output.contains("php::echo(fee / 10.0)"), "{output}");
    assert!(output.contains("user.name"), "{output}");
    assert!(
        output.contains("@if(php::boolval(route_is('a.*')))"),
        "{output}"
    );
}

#[test]
fn todos_keep_php_and_report_the_original_line() {
    let input = r#"<x-button :title="$theTitle" :data="new Example('a')">é</x-button>
@php
    $data = file_get_contents('/data');
    $converter = function () use (&$data) { return $data; };
    $x = Example::make();
@endphp
<?= $unported ?>
"#;
    let (output, file, _) = migration::migrate(input, "todo.blade.php", &Config::default());
    assert_eq!(file.pending, 5);
    assert_eq!(file.by_kind["io"], 1);
    assert_eq!(file.by_kind["closure"], 1);
    assert_eq!(file.by_kind["static-call"], 1);
    assert_eq!(file.by_kind["php-raw"], 2);
    assert_eq!(
        file.todos.iter().map(|t| t.line).collect::<Vec<_>>(),
        [1, 3, 4, 5, 7]
    );
    assert!(output.contains(":title=\"the_title\""));
    assert!(output.contains("use (&$data)"));
    assert!(output.contains("RUST-BLADE-TODO(io)"));
    assert!(output.contains("<?= $unported ?>"));
}

#[test]
fn arrays_loose_switch_and_php_block() {
    let input = r#"@php
$items = [];
foreach ($pairs as $key => [$x, $y]) {
  $items[] = ['x' => $x, $key => $y];
}
@endphp
@switch($number)
@case('01')One @break
@case('2')Two @break
@default Other
@endswitch
@json($items)
"#;
    let (output, file, _) = migration::migrate(input, "code.blade.php", &Config::default());
    assert_eq!(file.pending, 0);
    assert!(output.contains("let mut items = [];"), "{output}");
    assert!(output.contains("for (key, [x, y]) in pairs {"), "{output}");
    assert!(output.contains("items.push({ x, [key]: y });"), "{output}");
    assert!(
        output.contains("php::loose_eq(_oxblade_switch_"),
        "{output}"
    );
    assert!(output.contains("@case(0)One @break"));
    assert!(output.contains("@case(1)Two @break"));
}

#[test]
fn nullable_defaults_and_php_class_aliases() {
    let config = toml::from_str::<Config>(
        r#"
[classes]
'App\Rates' = 'crate::services::Rates'
[helpers]
'App\Rates::format' = 'format_rate'
"#,
    )
    .unwrap();
    let input = r#"@props(['limit' => null])
@if($limit){{ $limit }}@endif
@use('App\Rates', 'AppRates')
@php
    use Illuminate\Support\Str as Text;
    $label = Text::upper('lisbon');
@endphp
{{ AppRates::format($label) }}
"#;
    let (output, file, _) = migration::migrate(input, "props.blade.php", &config);
    assert_eq!(file.pending, 0, "{output}");
    assert!(output.contains("@if(php::boolval(limit))"), "{output}");
    assert!(
        output.contains("@let(label = str::upper('lisbon'))"),
        "{output}"
    );
    assert!(output.contains("{{ format_rate(label) }}"), "{output}");
}
