//! Migration-only extension renames and argument policies.

use std::collections::{BTreeMap, BTreeSet};

use clap::ValueEnum;
use oxblade::lexer::{DirectiveTable, TagNamespace};
use serde::Deserialize;

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Preset {
    Livewire,
}

impl Preset {
    pub(crate) fn renames(self) -> Renames {
        match self {
            Self::Livewire => Renames {
                tag_namespaces: [("livewire".into(), "oxwire".into())].into(),
                directives: [
                    ("livewire", "oxwire"),
                    ("livewireStyles", "oxwireStyles"),
                    ("livewireScripts", "oxwireScripts"),
                    ("livewireScriptConfig", "oxwireScriptConfig"),
                ]
                .into_iter()
                .map(|(from, to)| {
                    let arguments =
                        (from == "livewire").then(|| ArgumentTranslation { maps: [2].into() });
                    (
                        from.into(),
                        DirectiveRename {
                            to: to.into(),
                            arguments,
                        },
                    )
                })
                .collect(),
            },
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Renames {
    pub(crate) tag_namespaces: BTreeMap<String, String>,
    pub(crate) directives: BTreeMap<String, DirectiveRename>,
}

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DirectiveRename {
    pub(crate) to: String,
    pub(crate) arguments: Option<ArgumentTranslation>,
}

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ArgumentTranslation {
    #[serde(default)]
    pub(crate) maps: BTreeSet<usize>,
}

impl Renames {
    pub(crate) fn validate(&self) -> Result<(), String> {
        for (from, to) in &self.tag_namespaces {
            for namespace in [from, to] {
                TagNamespace::new(namespace, "component")
                    .map_err(|error| format!("invalid tag namespace {namespace:?}: {error}"))?;
            }
        }
        let directive_name = |name: &str| {
            name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        };
        for (from, rename) in &self.directives {
            for name in [from, &rename.to] {
                if !directive_name(name) {
                    return Err(format!(
                        "invalid directive name {name:?}: omit the leading @"
                    ));
                }
            }
            if rename
                .arguments
                .as_ref()
                .is_some_and(|args| args.maps.contains(&0))
            {
                return Err(format!("argument positions for @{from} start at 1"));
            }
        }
        Ok(())
    }

    pub(crate) fn tag_table(&self) -> DirectiveTable {
        let mut table = DirectiveTable::new();
        for namespace in self.tag_namespaces.keys() {
            // The component prefix is internal to the lossless lexer. We use its
            // source spans, not the canonical component name, to perform the rename.
            if let Ok(registration) = TagNamespace::new(namespace, "component") {
                table.register_tag_namespace(registration);
            }
        }
        table
    }
}
