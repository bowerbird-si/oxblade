use std::{
    collections::{BTreeMap, HashMap},
    env,
    fs::File,
    io::{BufRead, BufReader},
};

use serde_json::Value as Json;

use crate::{
    engine::{Environment, Limits, RenderBudget, RequestContext},
    extend::{StructuralInstrumentation, StructuralRender},
    loader::MemoryLoader,
    region::Registration,
    value::{Value, ValueMap},
};

#[test]
#[ignore = "requires a batch recorded from Livewire 4.4.11"]
fn native_round4_batch() -> Result<(), Box<dyn std::error::Error>> {
    let path = env::var("OXBLADE_NATIVE_MARKER_BATCH")?;
    let (mut compared, mut excluded, mut differences) = (0, 0, 0);
    let mut excluded_families = BTreeMap::<String, usize>::new();
    let excluded_path = env::var("OXBLADE_NATIVE_MARKER_EXCLUSIONS")?;
    let exclusions = BufReader::new(File::open(excluded_path)?)
        .lines()
        .map(|line| -> Result<_, Box<dyn std::error::Error>> {
            let row: Json = serde_json::from_str(&line?)?;
            Ok((
                row["row"].as_u64().ok_or("row")?,
                row["rust"].as_str().ok_or("source")?.to_owned(),
            ))
        })
        .collect::<Result<HashMap<_, _>, _>>()?;
    for (index, line) in BufReader::new(File::open(path)?).lines().enumerate() {
        let row: Json = serde_json::from_str(&line?)?;
        let source = row["rust"].as_str().ok_or("source")?;
        let full = format!("<main>{source}</main>");
        if let Some(excluded_source) = exclusions.get(&(index as u64)) {
            assert_eq!(source, excluded_source, "source mismatch at row {index}");
            excluded += 1;
            *excluded_families
                .entry(row["class"].as_str().ok_or("family")?.into())
                .or_default() += 1;
            continue;
        }
        let env = Environment::builder(MemoryLoader::new().view("page", full))
            .structural_instrumentation(
                StructuralInstrumentation::new(Registration::new("probe", "1")).markers(
                    "<!--[if BLOCK]><![endif]-->",
                    "<!--[if ENDBLOCK]><![endif]-->",
                ),
            )?
            .build();
        let data = ValueMap::from([
            ("a".into(), Value::Int(1)),
            ("b".into(), Value::Int(2)),
            ("rows".into(), Value::List(vec![Value::Int(1)])),
        ]);
        let request = RequestContext {
            budget: Some(
                RenderBudget::new(Limits::default())
                    .with_extension(StructuralRender::new().markers(true)),
            ),
            ..RequestContext::default()
        };
        let actual = env.render_layers("page", [data], &request, None);
        let expected = row["native"]
            .as_str()
            .map(|html| format!("<main>{html}</main>"));
        compared += 1;
        if !matches!((&actual, &expected), (Ok(actual), Some(expected)) if actual == expected) {
            differences += 1;
            if differences <= 40 {
                println!(
                    "DIFF {} {source:?} native={:?} rust={actual:?}",
                    row["class"], row["native"]
                );
            }
        }
    }
    assert_eq!(excluded, exclusions.len());
    println!("compared={compared} excluded={excluded} differences={differences}");
    println!("excluded families: {excluded_families:?}");
    assert_eq!(differences, 0);
    Ok(())
}
