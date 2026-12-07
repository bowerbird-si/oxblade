use std::fmt::Write;

use super::*;

const EXAMPLES: &str = include_str!("../../../design/EXAMPLES.md");

#[test]
fn example_snapshots() {
    let mut snapshot = String::new();
    let mut comparisons = String::new();
    let mut examples = 0;
    let mut fragments = 0;
    let mut exact_examples = 0;
    let mut exact_fragments = 0;
    let config = Config {
        extensions: fixture_extensions(false),
        ..Config::default()
    };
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
            let (generated, report, _) = migration::migrate(php, &file, &config);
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

fn fixture_extensions(extended: bool) -> crate::php::Extensions {
    // Match the common registrations in both conformance adapters.
    let mut directives = vec!["money"];
    if extended {
        directives.extend(["pair", "badge"]);
    }
    crate::php::Extensions {
        directives: directives.into_iter().map(str::to_owned).collect(),
        conditions: ["weekend".to_owned()].into(),
        include_aliases: ["fixtureRow".to_owned()].into(),
        ..crate::php::Extensions::default()
    }
}

#[test]
fn configured_blade_extensions_translate_only_registered_arguments() {
    let config = toml::from_str::<Config>(
        r#"
[extensions]
directives = ["money"]
conditions = ["weekend"]
include_aliases = ["fixtureRow"]
"#,
    )
    .unwrap();
    let input = r#"@money( $totalPrice )
@weekend($dayOfWeek)@elseweekend($nextDay)@endweekend
@unlessweekend($holiday)@endweekend
@fixtureRow(['row' => $currentRow]) @fixtureRow([])
<x-demo @money($totalPrice) @click="load()"/>
@Money($notRegistered) @fixturerow($unchanged) @elseother($unchanged)
<style>@media (min-width: 40em) {}</style>
@@money($escaped)
"#;
    let expected = r#"@money( total_price )
@weekend(day_of_week)@elseweekend(next_day)@endweekend
@unlessweekend(holiday)@endweekend
@fixtureRow({ row: current_row }) @fixtureRow({})
<x-demo @money(total_price) @click="load()"/>
@Money($notRegistered) @fixturerow($unchanged) @elseother($unchanged)
<style>@media (min-width: 40em) {}</style>
@@money($escaped)
"#;
    let (output, report, _) = migration::migrate(input, "registered.blade.php", &config);
    assert_eq!(report.pending, 0, "{output}");
    assert_eq!(output, expected);
    let (output, report, _) =
        migration::migrate("@money(exec($value))", "registered.blade.php", &config);
    assert_eq!(report.pending, 1, "{output}");
}

#[test]
fn registered_closure_directives_translate_their_header() {
    let config = toml::from_str::<Config>(
        r#"
[extensions]
closures = ["capture"]
"#,
    )
    .unwrap();
    let input = r#"@capture( $hello, $myName, $greeting = 'Hello', $none = null )
    {{ $greeting }}, {{ $myName }}!
@endcapture( $dropped )
A: {{ $hello('sky', $friendName) }}
"#;
    let expected = r#"@capture( hello, my_name, greeting = 'Hello', none = None )
    {{ php::echo(greeting) }}, {{ php::echo(my_name) }}!
@endcapture
A: {{ hello('sky', friend_name) }}
"#;
    let (output, report, _) = migration::migrate(input, "capture.blade.php", &config);
    assert_eq!(report.pending, 0, "{output}");
    assert_eq!(output, expected);
    // Anything but a target and plain parameters stays for the author.
    for (header, word) in [
        ("strlen($name)", "plain variable names"),
        ("$greeting = 'Hello'", "not a parameter with a default"),
        ("$items['key']", "plain variable names"),
    ] {
        let input = format!("@capture({header}) x @endcapture\n");
        let (output, report, _) = migration::migrate(&input, "capture.blade.php", &config);
        assert_eq!(report.pending, 1, "{output}");
        assert!(
            report.todos.iter().any(|todo| todo.message.contains(word)),
            "{header}: {:?}",
            report
                .todos
                .iter()
                .map(|todo| todo.message.as_str())
                .collect::<Vec<_>>()
        );
    }
    // Named call arguments on a template closure leave a TODO.
    let named_call = "@capture($hello, $name, $greeting = 'Hi') {{ $greeting }} {{ $name }} @endcapture\n{{ $hello(greeting: 'Yo', name: 'sky') }}\n";
    let (output, report, _) = migration::migrate(named_call, "capture.blade.php", &config);
    assert_eq!(report.pending, 1, "{output}");
    assert!(
        report
            .todos
            .iter()
            .any(|todo| todo.message.contains("named call arguments")),
        "{output}"
    );
    // A failing header does not bind the target for later calls.
    let bad_header = "@capture($hello, &$bad) x @endcapture\n{{ $hello() }}\n";
    let (output, report, _) = migration::migrate(bad_header, "capture.blade.php", &config);
    assert_eq!(report.pending, 2, "{output}");
    assert!(
        report.todos.iter().any(
            |todo| todo.message.contains("unknown-helper") || todo.message.contains("callable")
        ),
        "{output}"
    );
    // Without the registration the directive's arguments stay as written.
    let plain = toml::from_str::<Config>("").unwrap();
    let (output, _, _) = migration::migrate(input, "capture.blade.php", &plain);
    assert!(
        output.contains("@capture( $hello, $myName, $greeting = 'Hello', $none = null )"),
        "{output}"
    );
    assert!(output.contains("@endcapture( $dropped )"), "{output}");
}

#[test]
fn mappings_and_types_control_conversion() {
    let config = toml::from_str::<Config>(
        r#"
[helpers]
'\App\Icons::tint' = 'icon_tint'
'$isError' = 'is_error'
[classes]
'App\Rates' = 'crate::services::Rates'
[shared]
'request()->routeIs' = 'route_is'
'auth()->user()' = 'user'
[types]
'is_ready' = 'bool'
'total' = 'int'
'fee' = 'float'
'is_error()' = 'bool'
"#,
    )
    .unwrap();
    let input = r#"@inject('rates', \App\Rates::class)
@if($isReady && $total)
{{ \App\Icons::tint($camelName) }} {{ $fee / 10 }} {{ auth()->user()->name }}
@endif
@if(request()->routeIs('a.*')){{ route('a.show') }}@endif
<div @class(['alert', 'alert-danger' => $isError()])></div>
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
    assert!(output.contains("'alert-danger' => is_error()"), "{output}");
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
    assert!(
        output.contains("{{ php::echo(format_rate(label)) }}"),
        "{output}"
    );
}

#[test]
fn view_model_and_method_work_list() {
    let source = r#"@use('App\Support\Badge', 'Badge')
@php
$recentCities = \App\Models\City::latest()->get();
$local = $score + 1;
@endphp
<x-row :caption="$caption ?? 'Untitled'" :$camelCase />
@if($showBadge)
{{ Badge::label($city->scoreFor('safety')) }}
@endif
@foreach ($cities as $city)
{{ $city->scoreFor('walkability') }} {{ $city->count() }}
@endforeach
@isset($subtitle)
{{ $subtitle }}
@endisset
{{ $score + 2 }} {{ $rate * 2.5 }} {{ $local }}
{{ $city->scoreFor('traffic') }} {{ $person->scoreFor('traffic') }}
{{ new \App\Support\Badge($score) }}
"#;
    let config = toml::from_str::<Config>(
        r#"
[helpers]
'App\Support\Badge::label' = 'badge_label'
[models]
city = 'App\Models\City'
person = 'App\Models\Person'
"#,
    )
    .unwrap();
    let mut sources = work::Sources::default();
    for (path, php) in [
        (
            "app/Models/City.php",
            "<?php namespace App\\Models;\nclass City {\n public function scoreFor($factor) {\n     return $this->scores[$factor];\n }\n public function count() { return 9; }\n}",
        ),
        (
            "app/Models/Person.php",
            "<?php namespace App\\Models;\nclass Person { public function scoreFor($factor) { return 0; } }",
        ),
        (
            "app/Support/Badge.php",
            "<?php namespace App\\Support;\nclass Badge {\n public static function label($score) { return (string) $score; }\n public function __construct($score) {}\n}",
        ),
    ] {
        sources.index(path, php);
    }
    let (_, file, calls) = migration::migrate(source, "places/show.blade.php", &config);
    insta::assert_snapshot!("view_model", file.skeleton);
    let mut report = Report::default();
    report.add(file, calls, &sources, &config);
    assert_eq!(
        report.work_list["app\\models\\city::scorefor"].sites.len(),
        3
    );
    assert_eq!(
        report.work_list["app\\models\\city::count"]
            .definition
            .as_ref()
            .unwrap()
            .line,
        6
    );
    assert_eq!(
        report.work_list["app\\models\\person::scorefor"]
            .sites
            .len(),
        1
    );
    assert!(
        report.work_list["app\\support\\badge::label"]
            .definition
            .is_some()
    );
    insta::assert_snapshot!("app_work_list", report.markdown());
}

#[test]
fn does_not_list_loop_and_closure_variables_as_view_fields() {
    let source = r#"@foreach ($cities as $candidate)
{{ $candidate->name }}
@endforeach
@for ($index = 0; $index < $length; $index++)
{{ $index }}
@endfor
{{ collect($scores)->map(fn ($score) => $score * $weight) }}
<textarea>{{ $label ?? '' }}</textarea>
"#;
    let (_, file, _) = migration::migrate(source, "index.blade.php", &Config::default());
    let skeleton = file.skeleton;
    for name in ["candidate", "index", "score"] {
        assert!(!skeleton.contains(&format!("pub {name}:")), "{skeleton}");
    }
    assert!(
        skeleton.contains("pub cities: Vec<serde_json::Value>"),
        "{skeleton}"
    );
    assert!(skeleton.contains("pub label: Option<String>"), "{skeleton}");
    assert!(skeleton.contains("pub weight: i64"), "{skeleton}");
}

#[test]
fn finds_inherited_methods_and_service_calls() {
    let mut sources = work::Sources::default();
    sources.index(
        "app/City.php",
        "<?php namespace App; use App\\Support\\Scoring; class City extends Scoring {}",
    );
    sources.index("app/Support/Scoring.php",
        "<?php namespace App\\Support; trait Score { function scoreFor($factor) { return 1; } } class Scoring { use Score; }");
    let source = r#"{{ $city->scoreFor('safety') }}
{{ app(\App\City::class)->scoreFor('traffic') }}"#;
    let config = Config::default();
    let (_, file, calls) = migration::migrate(source, "index.blade.php", &config);
    let mut report = Report::default();
    report.add(file, calls, &sources, &config);
    assert_eq!(
        report.work_list["app\\support\\score::scorefor"]
            .sites
            .len(),
        2
    );
    assert!(report.work_list["app\\city"].definition.is_some());
}

fn render_migrated(php: &str, config: &Config, data: oxblade::value::ValueMap<'_>) -> String {
    use oxblade::loader::{Loader, Source};

    struct Template(String);
    impl Loader for Template {
        fn load(&self, name: &str) -> oxblade::error::Result<Source> {
            Ok(Source::new(name, self.0.as_str()))
        }
    }

    let (generated, report, _) = migration::migrate(php, "example.blade.php", config);
    assert_eq!(report.pending, 0, "{generated}");
    oxblade::engine::Environment::builder(Template(generated.clone()))
        .build()
        .render("example", data)
        .unwrap_or_else(|error| panic!("{error}\n{generated}"))
}

#[test]
fn higher_order_proxies_render_and_preserve_php_filter_keys() {
    use oxblade::value::Value;
    let config = toml::from_str::<Config>(
        r#"
[types]
items = "list"
"items[].active" = "bool"
"items[].name" = "string"
"#,
    )
    .unwrap();
    let input = r#"{{ $items->map->name }}|{{ $items->map->name->implode(', ') }}|@json($items->filter->active)|@json($items->filter->active->map->name)|@json($items->reject->tag)|{{ $items->contains->tag ? 'true' : 'false' }}|{{ collect($items)->last->active->name }}"#;
    let rows = serde_json::json!([
        {"name": "A", "active": false, "tag": "0"},
        {"name": "B", "active": true, "tag": " "},
        {"name": "C", "active": false, "tag": "1"}
    ]);
    assert_eq!(
        render_migrated(
            input,
            &config,
            [("items".into(), Value::Json(&rows))].into()
        ),
        r#"[&quot;A&quot;,&quot;B&quot;,&quot;C&quot;]|A, B, C|{"1":{"name":"B","active":true,"tag":" "}}|{"1":"B"}|[{"name":"A","active":false,"tag":"0"}]|true|B"#
    );
}

#[test]
fn explicit_collection_and_array_mapping_keep_empty_and_keyed_json_shapes() {
    assert_eq!(
        render_migrated(
            "@json(collect(null)->filter->active)|@json(array_map(fn ($value) => strtoupper($value), [2 => 'a']))",
            &Config::default(),
            Default::default(),
        ),
        r#"[]|{"2":"A"}"#
    );
}

#[test]
fn proxy_todos_identify_required_app_decisions() {
    let source = r#"{{ $items->map->name }}
{{ collect($items)->each->delete() }}
{{ collect($items)->filter->active() }}
{{ collect($items)->map->label($name) }}
{{ $items?->map->name }}
{{ collect($items)->unique->name }}"#;
    let config = toml::from_str::<Config>(
        r#"
[helpers]
'items[]->label' = 'item_label'
"#,
    )
    .unwrap();
    let (generated, report, _) = migration::migrate(source, "proxies.blade.php", &config);
    assert_eq!(report.pending, 6);
    for (todo, hint) in report.todos.iter().zip([
        "declare the receiver",
        "stop early on false",
        "map a pure item method",
        "evaluates them once",
        "nullable collection",
        "different PHP semantics",
    ]) {
        assert_eq!(todo.kind, "collection-proxy");
        assert!(todo.message.contains(hint), "{}", todo.message);
        assert!(generated.contains(hint), "{generated}");
    }
}

#[test]
fn proxy_methods_require_an_explicit_pure_mapping() {
    let config = toml::from_str::<Config>(
        r#"
[types]
items = "list"
"items[]->active()" = "bool"
"model.map" = "map"
[helpers]
'items[]->label' = 'item_label'
'items[]->active' = 'item_enabled'
"#,
    )
    .unwrap();
    let (output, file, _) = migration::migrate(
        "{{ $items->map->label('full') }} @json($items->filter->active()) {{ $model->map->title }}",
        "proxies.blade.php",
        &config,
    );
    assert_eq!(file.pending, 0);
    assert!(
        output.contains("items.map(|_oxblade_item| item_label(_oxblade_item, 'full'))"),
        "{output}"
    );
    assert!(
        output.contains("php::array_filter(items, |_oxblade_item| item_enabled(_oxblade_item))"),
        "{output}"
    );
    assert!(output.contains("model.map.title"), "{output}");
}

#[test]
fn typed_properties_and_loop_values_use_php_echo_formatting() {
    let config = toml::from_str::<Config>(
        r#"
[types]
items = "list"
"items[].flag" = "bool"
"items[].price" = "float"
title = "string"
subtitle = "string"
highlight = "bool"
"#,
    )
    .unwrap();
    let (output, file, _) = migration::migrate(
        "@props(['title', 'subtitle' => null, 'highlight' => null]) @foreach($items as $index => $item) @if($item->flag){{ $item->price }}@endif @if($index){{ $index }}@endif @endforeach @if($subtitle){{ $subtitle }}@endif {{ $highlight }}",
        "component.blade.php",
        &config,
    );
    assert_eq!(file.pending, 0, "{output}");
    for expected in [
        "@props(title: String, subtitle: Option<String> = None, highlight: Option<bool> = None)",
        "@if(item.flag){{ php::echo(item.price) }}",
        "@if(index != 0){{ index }}",
        "@if(php::boolval(subtitle)){{ php::echo(subtitle) }}",
        "{{ php::echo(highlight) }}",
    ] {
        assert!(output.contains(expected), "{output}");
    }
}

#[test]
fn literal_collections_supply_local_types_without_app_configuration() {
    assert_eq!(
        render_migrated(
            "@foreach([true, false] as $item){{ $item }}.@endforeach @foreach([2.0, 3.0] as $item){{ $item }}.@endforeach",
            &Config::default(),
            Default::default(),
        ),
        "1.. 2.3."
    );
}

#[test]
fn collection_and_array_comparisons_keep_php_coercion() {
    use oxblade::value::Value;

    let config = toml::from_str::<Config>(
        r#"
[types]
"items[].active" = "bool"
"items[].name" = "string"
"#,
    )
    .unwrap();
    let rows = serde_json::json!([
        {"code": "01", "active": false, "name": "first"},
        {"code": "1", "active": true, "name": "second"},
        {"active": true, "name": "missing"}
    ]);
    let input = r#"{{ $items->where('active', true)->pluck('name')->implode(',') }}|{{ $items->firstWhere('code', '1')->name }}|{{ $items->contains('code', '0001') ? 'true' : 'false' }}|{{ in_array('01', [1]) ? 'true' : 'false' }}|{{ implode(',', array_map(fn ($value) => strtoupper($value), ['pt', 'éz'])) }}"#;
    assert_eq!(
        render_migrated(
            input,
            &config,
            [("items".into(), Value::Json(&rows))].into(),
        ),
        "second,missing|first|true|true|PT,éZ"
    );
}

#[test]
fn lang_subcommand_routes_to_the_static_exporter() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("lang");
    let destination = dir.path().join("export");
    fs::create_dir_all(source.join("en")).unwrap();
    fs::write(
        source.join("en/messages.php"),
        "<?php return ['welcome' => 'Welcome, :name!'];",
    )
    .unwrap();

    let cli = Cli::try_parse_from([
        std::ffi::OsStr::new("oxblade"),
        std::ffi::OsStr::new("lang"),
        source.as_os_str(),
        std::ffi::OsStr::new("--out"),
        destination.as_os_str(),
    ])
    .unwrap();
    run(cli.command).unwrap();
    let dictionary: serde_json::Value =
        serde_json::from_slice(&fs::read(destination.join("en/messages.json")).unwrap()).unwrap();
    assert_eq!(
        dictionary,
        serde_json::json!({"welcome": "Welcome, :name!"})
    );
}

#[test]
fn issue_31_php_calls_follow_the_runtime_table() {
    let source = r#"
{{ array_key_exists(1, $rows) }} {{ is_numeric($size) }}
{{ preg_match($pattern, $subject) }} {{ is_array($rows) }}
{{ json_decode($text, true) }} {{ is_string($text) }} {{ is_null($size) }}
{{ array_slice($rows, 0) }} {{ array_fill(0, 3, $size) }} {{ array_column($rows, 'id') }}
"#;
    let (output, file, _) = migration::migrate(source, "functions.blade.php", &Config::default());
    assert_eq!(file.pending, 0, "{output}");
    for name in [
        "array_key_exists",
        "is_numeric",
        "preg_match",
        "is_array",
        "json_decode",
        "is_string",
        "is_null",
        "array_slice",
        "array_fill",
        "array_column",
    ] {
        let path = format!("php::{name}");
        assert!(oxblade::library::has_php_function(&path), "{path}");
        assert!(output.contains(&format!("{path}(")), "{output}");
    }

    let config = toml::from_str::<Config>("[helpers]\nlocal = 'php::missing'\n").unwrap();
    let source = r#"{{ array_chunk($rows, 2) }}
@if(local($subject))yes @endif
<x-card :item="local($subject)" />
@php $value = local($subject); @endphp
@switch (local($subject)) @case (1) yes @break @endswitch
@if (preg_match($pattern, $subject, $matches))yes @endif
{{ json_decode($text, flags: 1) }}
{{ 'php::missing()' }}
"#;
    let (output, file, _) = migration::migrate(source, "functions.blade.php", &config);
    assert_eq!(file.pending, 7, "{output}");
    assert_eq!(file.by_kind.get("php-function"), Some(&7));
    assert_eq!(file.converted, 1, "{output}");
    assert!(output.contains("{{ 'php::missing()' }}"), "{output}");
}

#[test]
fn issue_31_untyped_prop_accepts_a_css_size() {
    use oxblade::{engine::Environment, loader::MemoryLoader};

    let source = include_str!(
        "../../../conformance/cases/issue-31/untyped-props/views/components/size-card.blade.php"
    );
    let (output, file, _) =
        migration::migrate(source, "components/size-card.blade.php", &Config::default());
    assert_eq!(file.pending, 0, "{output}");
    assert!(output.contains("@props(size = 40)"), "{output}");
    assert!(
        file.warnings
            .iter()
            .any(|warning| warning.message.contains("Prop `size` stays untyped"))
    );

    let mut views = MemoryLoader::new();
    views.insert(
        "main",
        include_str!("../../../conformance/cases/issue-31/untyped-props/template.blade.php"),
    );
    views.insert("components.size-card", output);
    let output = Environment::builder(views)
        .build()
        .render("main", Default::default())
        .unwrap();
    assert_eq!(
        output,
        include_str!("../../../conformance/cases/issue-31/untyped-props/expected.html")
    );

    let config = toml::from_str::<Config>("[types]\nsize = 'int'\nother = 'string'\n").unwrap();
    let (output, _, _) = migration::migrate(
        "@props(['size' => 40, 'other' => null, 'extra' => false])",
        "props.blade.php",
        &config,
    );
    assert_eq!(
        output,
        "@props(size: i64 = 40, other: Option<String> = None, extra = false)"
    );
}

#[test]
fn issue_31_script_literals_stay_text_during_migration() {
    let source = include_str!(
        "../../../conformance/cases/issue-31/script-component-text/template.blade.php"
    );
    let (output, file, _) = migration::migrate(source, "scripts.blade.php", &Config::default());
    assert_eq!(file.pending, 0, "{output}");
    assert_eq!(
        output,
        include_str!(
            "../../../conformance/cases/issue-31/script-component-text/template.blade.html"
        )
        .replace("{{ greeting }}", "{{ php::echo(greeting) }}")
    );
}

#[test]
fn untyped_prop_defaults_preserve_php_echo() {
    use oxblade::{engine::Environment, loader::MemoryLoader};

    let source = include_str!("../../../conformance/cases/issue-31/prop-echo/template.blade.php");
    let (output, file, _) = migration::migrate(source, "props.blade.php", &Config::default());
    assert_eq!(file.pending, 0, "{output}");
    assert!(
        output.contains("@props(enabled = false, price = 1e20)"),
        "{output}"
    );
    assert!(output.contains("php::boolval(enabled)"), "{output}");
    let env = Environment::builder(MemoryLoader::new().view("main", output)).build();
    assert_eq!(
        env.render("main", Default::default()).unwrap(),
        include_str!("../../../conformance/cases/issue-31/prop-echo/expected.html")
    );
}

#[test]
fn untyped_prop_branches_preserve_php_echo() {
    use oxblade::{engine::Environment, loader::MemoryLoader};

    let source =
        include_str!("../../../conformance/cases/issue-31/prop-echo-branches/template.blade.php");
    let (output, file, _) = migration::migrate(source, "branches.blade.php", &Config::default());
    assert_eq!(file.pending, 0, "{output}");
    assert_eq!(
        output,
        include_str!("../../../conformance/cases/issue-31/prop-echo-branches/template.blade.html")
    );
    let env = Environment::builder(MemoryLoader::new().view("main", output)).build();
    assert_eq!(
        env.render("main", Default::default()).unwrap(),
        include_str!("../../../conformance/cases/issue-31/prop-echo-branches/expected.html")
    );
}

#[test]
fn migrated_collection_branches_match_laravel() {
    use oxblade::value::Value;

    let source =
        include_str!("../../../conformance/cases/wp39/branch-collection-echo/template.blade.php");
    let config = toml::from_str::<Config>(
        r#"
[types]
flag = "bool"
items = "collection"
missing = "collection"
empty = "collection"
"#,
    )
    .unwrap();
    let data = [
        ("flag".into(), Value::Bool(true)),
        ("nullable".into(), Value::Null),
        (
            "items".into(),
            Value::List(vec![Value::Int(1), Value::string("<label>")]),
        ),
        ("empty".into(), Value::List(vec![])),
    ]
    .into();
    assert_eq!(
        render_migrated(source, &config, data),
        include_str!("../../../conformance/cases/wp39/branch-collection-echo/expected.html")
    );
    let (generated, report, _) = migration::migrate(source, "page.blade.php", &config);
    assert_eq!(report.pending, 0, "{generated}");
    assert_eq!(
        generated,
        include_str!("../../../conformance/cases/wp39/branch-collection-echo/template.blade.html")
    );
}

#[test]
fn migrated_mixed_attribute_arrays_match_laravel() {
    use oxblade::{engine::Environment, loader::MemoryLoader, value::Value};

    let source =
        include_str!("../../../conformance/cases/wp39/mixed-attribute-keys/template.blade.php");
    let component = include_str!(
        "../../../conformance/cases/wp39/mixed-attribute-keys/views/components/mixed.blade.php"
    );
    let config = Config::default();
    let (page, page_report, _) = migration::migrate(source, "page.blade.php", &config);
    let (component, component_report, _) =
        migration::migrate(component, "mixed.blade.php", &config);
    assert_eq!(page_report.pending + component_report.pending, 0);
    assert_eq!(
        page,
        include_str!("../../../conformance/cases/wp39/mixed-attribute-keys/template.blade.html")
    );
    assert_eq!(
        component,
        include_str!(
            "../../../conformance/cases/wp39/mixed-attribute-keys/views/components/mixed.blade.html"
        )
    );
    let data: serde_json::Value = serde_json::from_str(include_str!(
        "../../../conformance/cases/wp39/mixed-attribute-keys/data.json"
    ))
    .unwrap();
    let data = data
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, value)| (key.clone(), Value::Json(value)))
        .collect();
    let env = Environment::builder(
        MemoryLoader::new()
            .view("page", page)
            .view("components.mixed", component),
    )
    .build();
    assert_eq!(
        env.render("page", data).unwrap(),
        include_str!("../../../conformance/cases/wp39/mixed-attribute-keys/expected.html")
    );
}

#[test]
fn migrated_explicit_collect_matches_laravel() {
    use oxblade::value::Value;

    let source =
        include_str!("../../../conformance/cases/wp45/explicit-collect/template.blade.php");
    let rows = serde_json::json!(["entry"]);
    let data = [
        ("scalar".into(), Value::string("<label>")),
        ("missing_value".into(), Value::Null),
        ("rows".into(), Value::Json(&rows)),
    ]
    .into();
    assert_eq!(
        render_migrated(source, &Config::default(), data),
        include_str!("../../../conformance/cases/wp45/explicit-collect/expected.html")
    );
}

#[test]
fn migrated_negative_array_keys_match_laravel() {
    let source =
        include_str!("../../../conformance/cases/wp45/negative-array-keys/template.blade.php");
    assert_eq!(
        render_migrated(source, &Config::default(), Default::default()),
        include_str!("../../../conformance/cases/wp45/negative-array-keys/expected.html")
    );
}

#[test]
fn migrated_numeric_css_keys_match_laravel() {
    use oxblade::{engine::Environment, loader::MemoryLoader};

    let source =
        include_str!("../../../conformance/cases/wp45/numeric-css-keys/template.blade.php");
    let component = include_str!(
        "../../../conformance/cases/wp45/numeric-css-keys/views/components/numeric-css.blade.php"
    );
    let config = Config::default();
    let (page, page_report, _) = migration::migrate(source, "page.blade.php", &config);
    let (component, component_report, _) =
        migration::migrate(component, "numeric-css.blade.php", &config);
    assert_eq!(page_report.pending + component_report.pending, 0);
    let env = Environment::builder(
        MemoryLoader::new()
            .view("page", page)
            .view("components.numeric-css", component),
    )
    .build();
    assert_eq!(
        env.render("page", Default::default()).unwrap(),
        include_str!("../../../conformance/cases/wp45/numeric-css-keys/expected.html")
    );
}

#[test]
fn computed_css_key_with_unknown_role_is_pending() {
    let source = "<div @class([$key => 'example'])></div>";
    let (_, report, _) = migration::migrate(source, "page.blade.php", &Config::default());
    assert_eq!(report.pending, 1);
    assert!(
        report.todos[0]
            .message
            .contains("PHP treats numeric keys as positional")
    );
}

mod corpus;
mod numeric_differential;

#[test]
fn migrated_collection_methods_match_laravel() {
    assert_eq!(
        render_migrated(
            include_str!(
                "../../../conformance/cases/wp47/collection-method-echo/template.blade.php"
            ),
            &Config::default(),
            Default::default(),
        ),
        include_str!("../../../conformance/cases/wp47/collection-method-echo/expected.html")
    );
}

#[test]
fn interpolated_named_css_keys_match_laravel() {
    use oxblade::value::Value;

    let fixture = serde_json::from_str::<serde_json::Value>(include_str!(
        "../../../conformance/cases/wp47/interpolated-css-keys/data.json"
    ))
    .unwrap();
    let data = fixture
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, value)| (key.clone(), Value::Json(value)))
        .collect();
    assert_eq!(
        render_migrated(
            include_str!(
                "../../../conformance/cases/wp47/interpolated-css-keys/template.blade.php"
            ),
            &Config::default(),
            data,
        ),
        include_str!("../../../conformance/cases/wp47/interpolated-css-keys/expected.html")
    );

    let (_, report, _) = migration::migrate(
        r#"<div @class(["0${key}" => 'maybe-numeric'])></div>"#,
        "ambiguous.blade.php",
        &Config::default(),
    );
    assert_eq!(report.pending, 1);
}

mod wp50;

mod wp53;

mod wp54;
mod wp56;
mod wp84;

#[test]
fn issue_31_only_untyped_numeric_comparison_bounds_need_conversion() {
    let source = "@props(['rows' => 5]) @for($i = 0; $i < $rows; $i++){{ $i }}@endfor";
    let config = toml::from_str::<Config>("[types]\nrows = 'int'\n").unwrap();
    let (typed, report, _) = migration::migrate(source, "list.blade.php", &config);
    assert_eq!(report.pending, 0, "{typed}");
    assert!(
        typed.contains("@props(rows: i64 = 5) @for(i in 0..rows)"),
        "{typed}"
    );

    let (dynamic, report, _) = migration::migrate(source, "list.blade.php", &Config::default());
    assert_eq!(report.pending, 0, "{dynamic}");
    assert!(
        dynamic.contains("@props(rows = 5) @for(i in 0..php::numeric_bound(rows))"),
        "{dynamic}"
    );

    let (literal, report, _) = migration::migrate(
        "@for($i = 0; $i <= 3; $i++){{ $i }}@endfor",
        "list.blade.php",
        &Config::default(),
    );
    assert_eq!(report.pending, 0, "{literal}");
    assert!(literal.contains("@for(i in 0..=3)"), "{literal}");

    let (unknown_start, report, _) = migration::migrate(
        "@for($i = $initial; $i < 3; $i++){{ $i }}@endfor",
        "list.blade.php",
        &Config::default(),
    );
    assert_eq!(report.by_kind.get("php-raw"), Some(&1), "{unknown_start}");
    assert!(
        unknown_start.contains("declare the initial counter as int"),
        "{unknown_start}"
    );
}

#[test]
fn issue_31_deferred_php_helpers_are_pending() {
    for call in [
        "pow(10, 23)",
        "pow(-2, 9007199254740993)",
        "array_merge(['name' => 'A'], ['B'])",
        "array_unique(['a', 'a', 'b'])",
        "array_unique($items, SORT_STRING)",
        "array_unique($items, SORT_REGULAR)",
        "array_unique($items, SORT_NUMERIC)",
        "array_unique($items, SORT_LOCALE_STRING)",
        "array_unique($items, $flags)",
    ] {
        let input = format!("{{{{ json_encode({call}) }}}}");
        let (output, report, _) = migration::migrate(&input, "list.blade.php", &Config::default());
        let helper = call.split_once('(').unwrap().0;
        assert_eq!(report.by_kind.get("php-function"), Some(&1), "{output}");
        assert!(!output.contains(&format!("php::{helper}(")), "{output}");
        assert!(!oxblade::library::has_php_function(&format!(
            "php::{helper}"
        )));
    }
}
