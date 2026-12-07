// Both suites run the same authored seeds. « and » stand for complete marker bytes.
// Source-token and capture exclusions assert Oxblade's preserved semantics.
// The mounted oracle records native bytes separately.
pub const FIXTURES: &[(&str, &str, &str)] = &[
    ("directive-argument-opener", "@json('@if')", "«\"@if\""),
    (
        "directive-argument-in-skipped-branch",
        "@if(false)@json('@if') @endif",
        "«»",
    ),
    (
        "directive-argument-on-alternate",
        "@if(true) A @elseif('@if' == '@if') B @endif",
        "« A «»",
    ),
    (
        "directive-argument-on-closer",
        "@if(true) A @endif('@if') Z",
        "« A « Z",
    ),
    (
        "relocated-closer-split-crlf",
        "<main>@if(true)X@endif| @endif\r{{-- --}}\nZ</main>",
        "<main>«X| @endif»Z</main>",
    ),
    ("if", "@if(true){{ \"X\" }}@endif", "«X»"),
    ("untaken", "@if(false){{ html }}@endif", "«»"),
    ("empty-branch", "@if(true)@else {{ missing }}@endif", "«»"),
    (
        "nested",
        "@if(true)@unless(false)Y @endunless @endif",
        "««Y » »",
    ),
    ("unless", "@unless(false)X @endunless", "«X »"),
    ("isset", "@isset(rows)X @endisset", "«X »"),
    (
        "if-comparison",
        "@if(a<b)X @endif @if(true)Y @endif",
        "«X » «Y »",
    ),
    (
        "echo-comparison",
        "{{ a<b }} @if(true)X @endif",
        "true «X »",
    ),
    // Livewire 4.4.11 sees PHP-equivalent literals during its tag scan.
    (
        "echo-tag-literal",
        r#"{{ "<b" }} @if(true)X @endif"#,
        "&lt;b X ",
    ),
    (
        "directive-tag-literal",
        r#"@if("<b" == "")Y @endif @if(true)X @endif"#,
        "« X ",
    ),
    (
        "directive-null-literal",
        "@if(false && a<None)Y @endif @if(true)X @endif",
        "« X ",
    ),
    (
        "tag-echo-apostrophe",
        r#"<img alt="{{ "Don't" }}"> @if(true)X @endif"#,
        r#"<img alt="Don&#039;t"> X "#,
    ),
    (
        "raw-echo-comparison",
        "{!! if a<b { closer } else { html } !!} @if(true)X @endif",
        "</li> «X »",
    ),
    (
        "has-section",
        "@section('name', 'value')@hasSection('name')X @endif",
        "X »",
    ),
    ("empty-spaced", "@empty ([])X @endempty", "«X »"),
    (
        "tag-quoted-directive",
        "<b title=\"@if(true)X @endif\">Y</b>",
        "<b title=\"X \">Y</b>",
    ),
    (
        "attribute-balance-if-double",
        r#"@if(true)<a title="@label(')@if(true)')"> OK </a> @endif"#,
        r#"<a title="@label(')@if(true)')"> OK </a> »"#,
    ),
    (
        "attribute-balance-if-single",
        r#"@if(true)<a title='@label(")@if(true)")'> OK </a> @endif"#,
        r#"<a title='@label(")@if(true)")'> OK </a> »"#,
    ),
    (
        "attribute-balance-unless-double",
        r#"@unless(false)<a title="@label(')@unless(false)')"> OK </a> @endunless"#,
        r#"<a title="@label(')@unless(false)')"> OK </a> »"#,
    ),
    (
        "attribute-balance-unless-single",
        r#"@unless(false)<a title='@label(")@unless(false)")'> OK </a> @endunless"#,
        r#"<a title='@label(")@unless(false)")'> OK </a> »"#,
    ),
    (
        "tag-split",
        "<b
@if(true)title='X' @endif>Y</b>",
        "<b
title='X' >Y</b>",
    ),
    (
        "switch-default",
        "@switch(0)@case(1)A @break @default B @break @endswitch",
        "« B »»",
    ),
    ("empty", "@empty([])X @endempty", "«X »"),
    ("error", "@error('email')X @enderror", "«»"),
    ("auth", "@auth X @elseauth Y @endauth", "«»"),
    ("guest", "@guest X @endguest", "« X »"),
    ("foreach", "@foreach(n in rows){{ n }}@endforeach", "«1»"),
    ("zero", "@foreach(n in []){{ n }}@endforeach", "«»"),
    (
        "forelse-filled",
        "@forelse(n in rows){{ n }}@empty E @endforelse",
        "«1»",
    ),
    (
        "forelse-empty",
        "@forelse(n in []){{ n }}@empty E @endforelse",
        "« E »",
    ),
    ("for", "@for(n in 1..3){{ n }}@endfor", "«12»"),
    (
        "while",
        "@let(mut n = 0)@while(n < 1){{ n }}@code(n += 1;)@endwhile",
        "«0»",
    ),
    (
        "switch-break",
        "@switch(1)@case(1)A @break @case(2)B @endswitch",
        "«A »»",
    ),
    (
        "switch-fallthrough",
        "@switch(1)@case(1)A @case(2)B @endswitch",
        "«A B »",
    ),
    (
        "continue-bool",
        "@foreach(n in [1, 2])@if(true)@continue(false)X @continue(true)Y @endif @endforeach",
        "««X »«X »»",
    ),
    (
        "break-depth",
        "@foreach(n in rows)@foreach(m in rows)@if(true)@break(2)Y @endif @endforeach @endforeach",
        "«««»»",
    ),
    (
        "continue-depth",
        "@foreach(n in [1, 2])@foreach(m in rows)@continue(2)X @endforeach @endforeach",
        "««»«»»",
    ),
    ("crlf", "@if(true)\r\nX \r\n@endif\r\n  Y", "«X \r\n»  Y"),
    (
        "iframe",
        "<iframe>@if(true)X @endif</iframe>",
        "<iframe>«X »</iframe>",
    ),
    (
        "textarea",
        "<textarea>@if(true)X @endif</textarea>",
        "<textarea>«X »</textarea>",
    ),
    (
        "script",
        "<script>@if(true)X @endif</script>",
        "<script>X </script>",
    ),
    (
        "style",
        "<style>@if(true)X @endif</style>",
        "<style>X </style>",
    ),
    (
        "protected",
        "@verbatim<script>@if(true)X @endif@endverbatim|@if(true)Y @endif",
        "<script>@if(true)X @endif|«Y »",
    ),
    (
        "blade-comment",
        "{{-- <script> --}}@if(true)Y @endif",
        "«Y »",
    ),
    (
        "tag-double",
        "<b title=\">\" @if(true)hidden @endif>Y</b>",
        "<b title=\">\" hidden >Y</b>",
    ),
    (
        "tag-single",
        "<b title='>' @if(true)hidden @endif>Y</b>",
        "<b title='>' hidden >Y</b>",
    ),
    (
        "tag-unquoted",
        "<b title=word @if(true)hidden @endif>Y</b>",
        "<b title=word hidden >Y</b>",
    ),
    (
        "tag-arguments",
        "<b @if(2 > 1)title={{ 2 > 1 }} @endif>Y</b>",
        "<b title=true >Y</b>",
    ),
    ("escaped", "@@if(true)X @@endif", "@if(true)X @endif"),
    (
        "literal-exit",
        "<ul>@foreach(n in rows)<li>A@break </li>@endforeach</ul>",
        "<ul>«<li>A@break </li>»</ul>",
    ),
    (
        "taken-exit",
        "<ul>@foreach(n in rows)<li>A @break </li>@endforeach</ul>",
        "<ul>«<li>A »»</ul>",
    ),
    (
        "echo-before-exit",
        "<ul>@foreach(n in rows)<li>A {{ closer }}@break </li>@endforeach</ul>",
        "<ul>«<li>A </li>»»</ul>",
    ),
    (
        "excluded-close",
        "@foreach(n in rows)<script>@endforeach</script>",
        "«<script></script>",
    ),
    (
        "excluded-open",
        "<div @foreach(n in rows)>@if(true)@break @endif @endforeach<span>A</span></div>",
        "<div >«»»<span>A</span></div>",
    ),
    (
        "attribute-capture",
        "@section('title')@if(true)X @endif\n@endsection<div title=\"@yield('title')\"></div>",
        "<div title=\"X \"></div>",
    ),
    (
        "callee-isolated",
        "@include('child')@if(true)X @endif",
        "<textarea>«X »",
    ),
    // Captured from a mounted Livewire 4.4.11 component, with smart keys off.
    (
        "repeated-if-close",
        "@if(true)X@endif| @endif",
        "«X| @endif»",
    ),
    (
        "repeated-unless-close",
        "@unless(false)X@endunless| @endunless",
        "«X| @endunless»",
    ),
    (
        "repeated-isset-close",
        "@isset(rows)X@endisset| @endisset",
        "«X| @endisset»",
    ),
    (
        "repeated-empty-close",
        "@empty([])X@endempty| @endempty",
        "«X| @endempty»",
    ),
    (
        "repeated-switch-close",
        "@switch(1)@case(1)X@endswitch| @endswitch",
        "«X| @endswitch»",
    ),
    (
        "repeated-foreach-close",
        "@foreach(n in rows)X@endforeach| @endforeach",
        "«X| @endforeach»",
    ),
    (
        "repeated-for-close",
        "@for(n in 0..1)X@endfor| @endfor",
        "«X| @endfor»",
    ),
    (
        "repeated-while-close",
        "@let(mut n = 0)@while(n < 1)@code(n += 1;)X@endwhile| @endwhile",
        "«X| @endwhile»",
    ),
    (
        "script-closer-comment",
        "<script>@if(true)let x = 1; @endif</script{{-- note --}}>",
        "<script>let x = 1; </script>",
    ),
    (
        "style-closer-comment",
        "<style>@if(true)X @endif</style{{-- note --}}>",
        "<style>X </style>",
    ),
    (
        "textarea-closer-comment",
        "<textarea>@if(true)X @endif</textarea{{-- note --}}>",
        "<textarea>«X »</textarea>",
    ),
    (
        "iframe-closer-comment",
        "<iframe>@if(true)X @endif</iframe{{-- note --}}>",
        "<iframe>«X »</iframe>",
    ),
    (
        "repeated-close-with-tail",
        "@if(false)X@endif| @endif|tail",
        "«| @endif»|tail",
    ),
    (
        "repeated-close-in-script",
        "@if(true)X@endif| <script> @endif</script>",
        "«X| <script> @endif</script>",
    ),
    (
        "repeated-forelse-close",
        "@forelse(n in rows)X @empty E@endforelse| @endforelse",
        "«X | @endforelse»",
    ),
    (
        "script-closer-split-by-comment",
        "<script>@if(true)X @endif</scr{{-- note --}}ipt>",
        "<script>X </script>",
    ),
    (
        "comment-adjacent-opener",
        "@if(true)@endif{{-- c --}}@if(true)@endif",
        "«»»",
    ),
    (
        "comment-adjacent-utf8",
        "é{{-- c --}}@if(true){{ 'X' }}@endif",
        "é«X»",
    ),
    (
        "relocated-if-open",
        "X@if(true)@if(true)@endif",
        "X@if(true)«»",
    ),
    (
        "relocated-if-open-with-body",
        "X@if(true)@if(true)Y @endif",
        "X@if(true)«Y »",
    ),
    (
        "relocated-if-open-tag",
        r#"X@if(true)<i title="@if(true)">Y @endif</i>"#,
        r#"X<i title="@if(true)">Y »</i>"#,
    ),
    (
        "relocated-close-after-at",
        "@if(true)X@endif@@endif",
        "«X@@endif»",
    ),
    (
        "relocated-close-after-at-escaped",
        "@if(true)X@endif @@endif| @endif",
        "«X@endif @endif| »",
    ),
    // PHP equivalents use variables ($a<!$b), a length call
    // ($a<\count($rows)), and a call without a leading sigil ($a<Some($x)).
    (
        "directive-negated-comparison",
        "@if(false && a<!b)Y @endif @if(true)X @endif",
        "«» «X »",
    ),
    (
        "directive-method-comparison",
        "@if(a<rows.len())Y @endif @if(true)X @endif",
        "«» «X »",
    ),
    (
        "directive-constructor-comparison",
        "@if(false && a<Some(x))Y @endif @if(true)X @endif",
        "« X ",
    ),
    (
        "relocated-if-open-empty-skipped-branch",
        "X@if(false)@if(false)@endif",
        "X»",
    ),
    (
        "relocated-if-open-with-skipped-literal-and-comment",
        "X@if(false)Y{{--ignore--}}|@if(false)Z @endif",
        "X»",
    ),
    (
        "relocated-if-open-with-taken-literal",
        "X@if(true)Y|@if(true)\nZ @endif",
        "XY|@if(true)«\nZ »",
    ),
    (
        "relocated-if-open-within-skipped-branch",
        "@unless(true)X@if(false)Y|@if(false)Z @endif @endunless",
        "«»",
    ),
    (
        "comment-exposed-escaped-closer",
        "@if(true)@endif{{--c--}}@@endif",
        "«»@endif»",
    ),
    (
        "comment-exposed-escaped-closer-with-arguments",
        "@if(true)@endif{{--c--}}@@endif (foo)",
        "«»@endif(foo)»",
    ),
    (
        "relocated-closer-lf",
        "@if(true)X@endif| @endif\nZ",
        "«X| @endif»Z",
    ),
    (
        "relocated-closer-crlf",
        "@if(true)X@endif| @endif\r\nZ",
        "«X| @endif»Z",
    ),
    (
        "relocated-closer-comment-lf",
        "@if(true)X@endif| @endif{{--c--}}\nZ",
        "«X@endif| »Z",
    ),
    (
        "relocated-closer-comment-crlf-skipped",
        "@unless(true)X@endunless| @endunless{{--c--}}\r\nZ",
        "«»Z",
    ),
    (
        "relocated-closer-comment-escape",
        "@if(true)X@endif| @endif{{--c--}}@@Z|",
        "«X@endif| »@Z|",
    ),
    ("escape-after-closer", "@if(true)@endif@@Z", "«»@@Z"),
    (
        "relocated-if-open-after-word-adjacent-escape",
        "a@if (true)|z_@csrf|1@method('GET')|a@@if (true)|@endif|foo@example.com",
        "a|z_@csrf|1@method('GET')|a@@if (true)«|»|foo@example.com",
    ),
    (
        "relocated-if-open-negated-comparison",
        "X@if(false && a<!b)@if(false && a<!b)@endif",
        "X»",
    ),
    (
        "relocated-if-open-escaped-echo",
        "X@if(false)@{{ 'Y' }}|@if(false)Z @endif",
        "X»",
    ),
    (
        "relocated-if-open-escaped-raw-echo",
        "X@if(true)@{!! 'Y' !!}|@if(true)Z @endif",
        "X{!! 'Y' !!}|@if(true)«Z »",
    ),
    (
        "relocated-closer-escaped-echo",
        "@if(false)X@endif|@{{ 'Y' }} @endif Z",
        "«» Z",
    ),
    (
        "relocated-closer-escaped-raw-echo",
        "@if(false)X@endif|@{!! 'Y' !!} @endif Z",
        "«» Z",
    ),
    (
        "closer-with-unknown-statement-in-echo",
        "@if(false)X@endif|{{ '@unknown' }} @endif Z",
        "«» Z",
    ),
    (
        "closer-with-unknown-statement-in-escaped-raw-echo",
        "@if(true)X@endif|@{!! '@unknown::foo (x)' !!} @endif Z",
        "«X@endif|{!! '@unknown::foo (x)' !!} » Z",
    ),
    (
        "escape-after-closer-comment-arguments",
        "@if(true)@endif@@Z{{--c--}} (x)",
        "«»@@Z (x)",
    ),
    (
        "relocated-closer-cr",
        "@if(true)X@endif| @endif\rZ",
        "«X| @endif»Z",
    ),
    (
        "relocated-closer-eof",
        "@if(true)X@endif| @endif",
        "«X| @endif»",
    ),
    ("text", "Hello", "Hello"),
];
