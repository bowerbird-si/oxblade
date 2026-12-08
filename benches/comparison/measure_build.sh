#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OXBLADE_CRATE="$(cd "$SCRIPT_DIR/../../crates/oxblade" && pwd)"
JOBS="${JOBS:-2}"

WORK="$(mktemp -d "${TMPDIR:-/tmp}/oxblade-build-bench.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

now_ns() {
    python3 -c 'import time; print(time.monotonic_ns())'
}

file_size() {
    python3 -c 'import os, sys; print(os.path.getsize(sys.argv[1]))' "$1"
}

fmt_secs() {
    python3 -c "print(f'{($2 - $1) / 1e9:.2f}')"
}

fmt_kib() {
    python3 -c "print(f'{$1 / 1024:.1f}')"
}

measure_engine() {
    local engine="$1"
    local kind="$2"
    local tpl_rel="$3"
    if [[ -n "${ONLY:-}" && ",$ONLY," != *",$engine,"* ]]; then
        return 0
    fi
    local dir="$WORK/$engine"
    local target="$WORK/target-$engine"
    local pkg="bench-${engine//_/-}"
    mkdir -p "$dir/src" "$target"

    local t0 t1 clean_s edit_s raw_bytes strip_bytes bin
    t0="$(now_ns)"
    if ! CARGO_TARGET_DIR="$target" CARGO_INCREMENTAL=0 PCRE2_SYS_STATIC=1 \
        nice -n 10 cargo build --manifest-path "$dir/Cargo.toml" --release -j "$JOBS" --offline \
        >"$WORK/$engine.log" 2>&1; then
        cat "$WORK/$engine.log" >&2
        exit 1
    fi
    t1="$(now_ns)"
    clean_s="$(fmt_secs "$t0" "$t1")"

    bin="$target/release/$pkg"
    # Verify initial binary runs and produces expected output
    local out_before
    out_before="$("$bin")"
    if [[ "$out_before" != *"City &lt;0&gt; &amp; region:0"* && "$out_before" != *"City &#60;0&#62; &#38; region:0"* ]]; then
        echo "ERROR: unexpected output from $engine: $out_before" >&2
        exit 1
    fi

    raw_bytes="$(file_size "$bin")"
    strip -o "$bin.stripped" "$bin"
    strip_bytes="$(file_size "$bin.stripped")"

    if [[ "$kind" == "runtime" ]]; then
        edit_s="0.00"
    else
        # Edit one literal tag in the template and measure incremental release rebuild
        python3 -c 'import pathlib, sys; p = pathlib.Path(sys.argv[1]); p.write_text(p.read_text().replace("<li>", "<li class=\"r\">", 1))' "$dir/$tpl_rel"
        t0="$(now_ns)"
        if ! CARGO_TARGET_DIR="$target" CARGO_INCREMENTAL=0 PCRE2_SYS_STATIC=1 \
            nice -n 10 cargo build --manifest-path "$dir/Cargo.toml" --release -j "$JOBS" --offline \
            >"$WORK/$engine-edit.log" 2>&1; then
            cat "$WORK/$engine-edit.log" >&2
            exit 1
        fi
        t1="$(now_ns)"
        edit_s="$(fmt_secs "$t0" "$t1")"
        local out_after
        out_after="$("$bin")"
        if [[ "$out_after" != *'<li class="r">'* ]]; then
            # Some proc-macros do not emit include_bytes! dependency tracking; touch main.rs to force rebuild
            touch "$dir/src/main.rs"
            t0="$(now_ns)"
            if ! CARGO_TARGET_DIR="$target" CARGO_INCREMENTAL=0 PCRE2_SYS_STATIC=1 \
                nice -n 10 cargo build --manifest-path "$dir/Cargo.toml" --release -j "$JOBS" --offline \
                >"$WORK/$engine-edit2.log" 2>&1; then
                cat "$WORK/$engine-edit2.log" >&2
                exit 1
            fi
            t1="$(now_ns)"
            out_after="$("$bin")"
            if [[ "$out_after" != *'<li class="r">'* ]]; then
                echo "ERROR: template edit did not take effect for $engine after fallback rebuild: $out_after" >&2
                exit 1
            fi
            edit_s="$(fmt_secs "$t0" "$t1")*"
        fi
    fi

    printf "| %-22s | %8s s | %8s s | %9s KiB | %9s KiB |\n" \
        "$engine" "$clean_s" "$edit_s" "$(fmt_kib "$raw_bytes")" "$(fmt_kib "$strip_bytes")"

    rm -rf "$target"
}

# 1. oxblade
mkdir -p "$WORK/oxblade/src"
cat > "$WORK/oxblade/Cargo.toml" <<EOF
[package]
name = "bench-oxblade"
version = "0.1.0"
edition = "2024"

[dependencies]
oxblade = { path = "$OXBLADE_CRATE" }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
EOF
cat > "$WORK/oxblade/src/main.rs" <<'EOF'
use oxblade::{engine::Environment, loader::MemoryLoader, value::{Value, ValueMap}};
use serde::Serialize;

#[derive(Serialize)]
struct Row { name: String, rank: usize }

fn main() {
    let rows: Vec<Row> = (0..1000).rev().map(|rank| Row { name: format!("City <{rank}> & region"), rank }).collect();
    let json = serde_json::json!({ "rows": rows });
    let loader = MemoryLoader::new().view("main", "@foreach(row in rows)<li>{{ row.name }}:{{ row.rank }}</li>@endforeach");
    let env = Environment::builder(loader).build();
    let mut map = ValueMap::new();
    map.insert("rows".into(), Value::Json(&json["rows"]));
    let out = env.render("main", map).unwrap();
    println!("{}", &out[out.len().saturating_sub(64)..]);
}
EOF

# 1b. oxblade_minimal (default-features = false)
mkdir -p "$WORK/oxblade_minimal/src"
cat > "$WORK/oxblade_minimal/Cargo.toml" <<EOF
[package]
name = "bench-oxblade-minimal"
version = "0.1.0"
edition = "2024"

[dependencies]
oxblade = { path = "$OXBLADE_CRATE", default-features = false }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
EOF
cat > "$WORK/oxblade_minimal/src/main.rs" <<'EOF'
use oxblade::{engine::Environment, loader::MemoryLoader, value::{Value, ValueMap}};
use serde::Serialize;

#[derive(Serialize)]
struct Row { name: String, rank: usize }

fn main() {
    let rows: Vec<Row> = (0..1000).rev().map(|rank| Row { name: format!("City <{rank}> & region"), rank }).collect();
    let json = serde_json::json!({ "rows": rows });
    let loader = MemoryLoader::new().view("main", "@foreach(row in rows)<li>{{ row.name }}:{{ row.rank }}</li>@endforeach");
    let env = Environment::builder(loader).build();
    let mut map = ValueMap::new();
    map.insert("rows".into(), Value::Json(&json["rows"]));
    let out = env.render("main", map).unwrap();
    println!("{}", &out[out.len().saturating_sub(64)..]);
}
EOF

# 1c. oxblade_minimal_derive (default-features = false, features = ["derive"] with render_data)
mkdir -p "$WORK/oxblade_minimal_derive/src"
cat > "$WORK/oxblade_minimal_derive/Cargo.toml" <<EOF
[package]
name = "bench-oxblade-minimal-derive"
version = "0.1.0"
edition = "2024"

[dependencies]
oxblade = { path = "$OXBLADE_CRATE", default-features = false, features = ["derive"] }
EOF
cat > "$WORK/oxblade_minimal_derive/src/main.rs" <<'EOF'
use oxblade::{TemplateData, engine::Environment, loader::MemoryLoader};

#[derive(TemplateData)]
struct Page { rows: Vec<Row> }

#[derive(TemplateData)]
struct Row { name: String, rank: usize }

fn main() {
    let page = Page {
        rows: (0..1000).rev().map(|rank| Row { name: format!("City <{rank}> & region"), rank }).collect(),
    };
    let loader = MemoryLoader::new().view("main", "@foreach(row in rows)<li>{{ row.name }}:{{ row.rank }}</li>@endforeach");
    let env = Environment::builder(loader).build();
    let out = env.render_data("main", &page).unwrap();
    println!("{}", &out[out.len().saturating_sub(64)..]);
}
EOF

# 1d. oxblade_compiled (AOT build.rs with default-features = false)
mkdir -p "$WORK/oxblade_compiled/src" "$WORK/oxblade_compiled/views"
cat > "$WORK/oxblade_compiled/Cargo.toml" <<EOF
[package]
name = "bench-oxblade-compiled"
version = "0.1.0"
edition = "2024"

[dependencies]
oxblade = { path = "$OXBLADE_CRATE", default-features = false }

[build-dependencies]
oxblade = { path = "$OXBLADE_CRATE", default-features = false }
EOF
cat > "$WORK/oxblade_compiled/build.rs" <<'EOF'
fn main() {
    oxblade::aot::Builder::new("views")
        .compile()
        .expect("compile Blade templates");
}
EOF
printf '%s' '@foreach(row in rows)<li>{{ row.name }}:{{ row.rank }}</li>@endforeach' \
    > "$WORK/oxblade_compiled/views/loop.blade.html"
cat > "$WORK/oxblade_compiled/src/main.rs" <<'EOF'
use oxblade::aot::CompiledTemplate;

oxblade::include_compiled_templates!();

struct Row { name: String, rank: usize }

struct LoopView<'a> { rows: &'a [Row] }
bind_template!(impl<'a> LoopView<'a> => "loop");

fn main() {
    let rows: Vec<Row> = (0..1000).rev().map(|rank| Row { name: format!("City <{rank}> & region"), rank }).collect();
    let out = LoopView { rows: &rows }.render().unwrap();
    println!("{}", &out[out.len().saturating_sub(64)..]);
}
EOF

# 2. minijinja
mkdir -p "$WORK/minijinja/src"
cat > "$WORK/minijinja/Cargo.toml" <<'EOF'
[package]
name = "bench-minijinja"
version = "0.1.0"
edition = "2024"

[dependencies]
minijinja = { version = "3.1", features = ["json", "urlencode", "loop_controls", "preserve_order", "serde"] }
serde = { version = "1", features = ["derive"] }
EOF
cat > "$WORK/minijinja/src/main.rs" <<'EOF'
use minijinja::{AutoEscape, Environment, Value, value::Serde};
use serde::Serialize;

#[derive(Serialize)]
struct Page { rows: Vec<Row> }
#[derive(Serialize)]
struct Row { name: String, rank: usize }

fn main() {
    let page = Page {
        rows: (0..1000).rev().map(|rank| Row { name: format!("City <{rank}> & region"), rank }).collect(),
    };
    let mut env = Environment::new();
    env.set_auto_escape_callback(|_| AutoEscape::Html);
    env.add_template("main", "{% for row in rows %}<li>{{ row.name }}:{{ row.rank }}</li>{% endfor %}").unwrap();
    let out = env.get_template("main").unwrap().render(Value::from(Serde(&page))).unwrap();
    println!("{}", &out[out.len().saturating_sub(64)..]);
}
EOF

# 3. rustblade_runtime
mkdir -p "$WORK/rustblade_runtime/src"
cat > "$WORK/rustblade_runtime/Cargo.toml" <<'EOF'
[package]
name = "bench-rustblade-runtime"
version = "0.1.0"
edition = "2024"

[dependencies]
rustblade = "0.5"
serde = { version = "1", features = ["derive"] }
EOF
cat > "$WORK/rustblade_runtime/src/main.rs" <<'EOF'
use rustblade::{MemoryLoader, RustBlade};
use serde::Serialize;

#[derive(Serialize)]
struct Page { rows: Vec<Row> }
#[derive(Serialize)]
struct Row { name: String, rank: usize }

fn main() {
    let page = Page {
        rows: (0..1000).rev().map(|rank| Row { name: format!("City <{rank}> & region"), rank }).collect(),
    };
    let loader = MemoryLoader::new().with("main", "@foreach(rows as row)<li>{{ row.name }}:{{ row.rank }}</li>@endforeach");
    let rb = RustBlade::builder().loader(loader).build();
    let out = rb.render("main", &page).unwrap();
    println!("{}", &out[out.len().saturating_sub(64)..]);
}
EOF

# 4. rustblade_compiled
mkdir -p "$WORK/rustblade_compiled/src" "$WORK/rustblade_compiled/resources/views"
cat > "$WORK/rustblade_compiled/Cargo.toml" <<'EOF'
[package]
name = "bench-rustblade-compiled"
version = "0.1.0"
edition = "2024"

[dependencies]
rustblade = { version = "0.5", features = ["derive"] }
EOF
printf '%s' '@foreach(rows as row)<li>{{ row.name }}:{{ row.rank }}</li>@endforeach' \
    > "$WORK/rustblade_compiled/resources/views/loop.blade.rs"
cat > "$WORK/rustblade_compiled/src/main.rs" <<'EOF'
struct Row { name: String, rank: usize }

fn main() {
    let rows: Vec<Row> = (0..1000).rev().map(|rank| Row { name: format!("City <{rank}> & region"), rank }).collect();
    let out = rustblade::view!("loop", rows = &rows);
    println!("{}", &out[out.len().saturating_sub(64)..]);
}
EOF

# 5. askama
mkdir -p "$WORK/askama/src" "$WORK/askama/templates"
cat > "$WORK/askama/Cargo.toml" <<'EOF'
[package]
name = "bench-askama"
version = "0.1.0"
edition = "2024"

[dependencies]
askama = "0.16"
EOF
printf '%s' '{% for row in rows %}<li>{{ row.name }}:{{ row.rank }}</li>{% endfor %}' \
    > "$WORK/askama/templates/loop.html"
cat > "$WORK/askama/src/main.rs" <<'EOF'
use askama::Template;

struct Row { name: String, rank: usize }

#[derive(Template)]
#[template(path = "loop.html")]
struct LoopTpl<'a> { rows: &'a [Row] }

fn main() {
    let rows: Vec<Row> = (0..1000).rev().map(|rank| Row { name: format!("City <{rank}> & region"), rank }).collect();
    let out = LoopTpl { rows: &rows }.render().unwrap();
    println!("{}", &out[out.len().saturating_sub(64)..]);
}
EOF

# 6. sailfish
mkdir -p "$WORK/sailfish/src" "$WORK/sailfish/templates"
cat > "$WORK/sailfish/Cargo.toml" <<'EOF'
[package]
name = "bench-sailfish"
version = "0.1.0"
edition = "2024"

[dependencies]
sailfish = "0.11"
EOF
printf '%s' '<% for row in rows { %><li><%= row.name %>:<%= row.rank %></li><% } %>' \
    > "$WORK/sailfish/templates/loop.stpl"
cat > "$WORK/sailfish/src/main.rs" <<'EOF'
use sailfish::TemplateSimple;

struct Row { name: String, rank: usize }

#[derive(TemplateSimple)]
#[template(path = "loop.stpl")]
struct LoopTpl<'a> { rows: &'a [Row] }

fn main() {
    let rows: Vec<Row> = (0..1000).rev().map(|rank| Row { name: format!("City <{rank}> & region"), rank }).collect();
    let out = LoopTpl { rows: &rows }.render_once().unwrap();
    println!("{}", &out[out.len().saturating_sub(64)..]);
}
EOF

echo "| Engine                 | Clean build | Template edit | Unstripped    | Stripped      |"
echo "| ---                    |        ---: |          ---: |          ---: |          ---: |"
measure_engine oxblade                runtime  ""
measure_engine oxblade_minimal        runtime  ""
measure_engine oxblade_minimal_derive runtime  ""
measure_engine oxblade_compiled       compiled "views/loop.blade.html"
measure_engine minijinja              runtime  ""
measure_engine rustblade_runtime      runtime  ""
measure_engine rustblade_compiled     compiled "resources/views/loop.blade.rs"
measure_engine askama                 compiled "templates/loop.html"
measure_engine sailfish               compiled "templates/loop.stpl"
