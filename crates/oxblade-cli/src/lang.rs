//! Migration of static PHP language arrays to oxblade's JSON dictionaries.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde_json::Value;

use crate::{
    destination::Destination,
    lang_parser::{MAX_DEPTH, parse},
};

/// Converts a Laravel `lang` directory and returns the number of exported files.
///
/// Copies root locale JSON files byte for byte and exports literal PHP arrays from locale
/// directories without evaluating PHP. Validates all input files before writing the exports.
/// Existing destination files of the same name are replaced. Package language overrides
/// (`lang/vendor`) and symbolic links in the source tree are skipped.
pub(crate) fn migrate(source: &Path, destination: &Path) -> Result<usize, String> {
    let mut exports = Vec::new();
    for entry in entries(source)? {
        let path = entry.path();
        let kind = entry.file_type().map_err(|error| at(&path, error))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if kind.is_file() && path.extension().is_some_and(|ext| ext == "json") {
            let bytes = fs::read(&path).map_err(|error| at(&path, error))?;
            let value: Value = serde_json::from_slice(&bytes).map_err(|error| at(&path, error))?;
            if !value.is_object() && !value.is_array() {
                return Err(at(&path, "expected a JSON object or array"));
            }
            exports.push((PathBuf::from(name), bytes));
        } else if kind.is_dir() && name != "vendor" {
            groups(&path, Path::new(name), &mut exports, 0)?;
        }
    }
    if !exports.is_empty() {
        let output = Destination::open(destination).map_err(|error| at(destination, error))?;
        for (name, contents) in &exports {
            output
                .write(name, contents, true)
                .map_err(|error| at(&destination.join(name), error))?;
        }
    }
    Ok(exports.len())
}

fn groups(
    source: &Path,
    relative: &Path,
    exports: &mut Vec<(PathBuf, Vec<u8>)>,
    depth: usize,
) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err(at(source, "language directory nesting limit exceeded"));
    }
    for entry in entries(source)? {
        let path = entry.path();
        let kind = entry.file_type().map_err(|error| at(&path, error))?;
        let name = relative.join(entry.file_name());
        if kind.is_dir() {
            groups(&path, &name, exports, depth + 1)?;
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "php") {
            let php = fs::read_to_string(&path).map_err(|error| at(&path, error))?;
            let group = parse(&php).map_err(|issue| at(&path, issue.1))?;
            let mut json = serde_json::to_vec_pretty(&group).map_err(|error| at(&path, error))?;
            json.push(b'\n');
            exports.push((name.with_extension("json"), json));
        }
    }
    Ok(())
}

fn entries(path: &Path) -> Result<Vec<fs::DirEntry>, String> {
    let mut entries = fs::read_dir(path)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|error| at(path, error))?;
    entries.sort_by_key(fs::DirEntry::file_name);
    Ok(entries)
}

fn at(path: &Path, message: impl std::fmt::Display) -> String {
    format!("{}: {message}", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxblade::translate::{JsonTranslator, Number, Translator};
    use serde_json::json;

    #[test]
    fn converts_php_groups_and_copies_json_locale_files() {
        let root = tempfile::tempdir().unwrap();
        let input = root.path().join("input");
        let output = root.path().join("output");
        fs::create_dir_all(input.join("fr/account")).unwrap();
        fs::create_dir_all(input.join("vendor/package/fr")).unwrap();
        fs::write(input.join("vendor/package/fr/misc.php"), "ignored").unwrap();
        fs::write(
            input.join("fr/account/messages.php"),
            r#"<?php
                declare(strict_types=1);
                return [
                    'nested' => array('greeting' => "Bienvenue, :Name\n"),
                    'plural' => '{1} :count pomme|' . '[2,*] :count pommes',
                    'document' => <<<'MESSAGE'
                    Contact :name
                    Details
                    MESSAGE,
                    'list' => ['a', 'b'],
                    'numeric' => [-5 => 'first', 'next', '04' => 'padded'],
                    'duplicate' => 'before',
                    'duplicate' => 'after',
                ];
            "#,
        )
        .unwrap();
        let locale = b"{ \"Hello\": \"Bonjour\" }\n";
        fs::write(input.join("fr.json"), locale).unwrap();

        assert_eq!(migrate(&input, &output).unwrap(), 2);
        assert_eq!(fs::read(output.join("fr.json")).unwrap(), locale);
        let path = output.join("fr/account/messages.json");
        let values: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(
            values,
            json!({
                "nested": {"greeting": "Bienvenue, :Name\n"},
                "plural": "{1} :count pomme|[2,*] :count pommes",
                "document": "Contact :name\nDetails",
                "list": ["a", "b"],
                "numeric": {"-5": "first", "-4": "next", "04": "padded"},
                "duplicate": "after",
            })
        );
        let translator = JsonTranslator::load(output, "fr").unwrap();
        assert_eq!(
            translator.get("account/messages.nested.greeting", &[("name", "ana")], None),
            "Bienvenue, Ana\n"
        );
        assert_eq!(
            translator.choice("account/messages.plural", Number::from(2), &[], None),
            "2 pommes"
        );
    }

    #[test]
    fn rejects_executable_php_before_writing_dictionaries() {
        let root = tempfile::tempdir().unwrap();
        let input = root.path().join("input");
        let output = root.path().join("output");
        fs::create_dir_all(input.join("fr")).unwrap();
        fs::write(input.join("en.json"), "{}").unwrap();
        fs::write(
            input.join("fr/messages.php"),
            "<?php return ['name' => getenv('NAME')];",
        )
        .unwrap();

        let error = migrate(&input, &output).unwrap_err();
        assert!(error.contains("fr/messages.php"), "{error}");
        assert!(error.contains("unsupported expression"), "{error}");
        assert!(!output.exists());
    }
}

#[cfg(all(test, unix))]
mod destination_tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn redirected_language_outputs_leave_outside_files_unchanged() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("lang");
        let output = temp.path().join("out");
        let outside = temp.path().join("outside");
        fs::create_dir_all(source.join("en")).unwrap();
        fs::create_dir(&output).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(source.join("en.json"), "{}").unwrap();
        fs::write(outside.join("messages.json"), "keep").unwrap();
        symlink(outside.join("messages.json"), output.join("en.json")).unwrap();
        assert!(migrate(&source, &output).is_err());
        assert_eq!(
            fs::read_to_string(outside.join("messages.json")).unwrap(),
            "keep"
        );

        fs::remove_file(output.join("en.json")).unwrap();
        fs::write(
            source.join("en/messages.php"),
            "<?php return ['ok' => 'yes'];",
        )
        .unwrap();
        symlink(&outside, output.join("en")).unwrap();
        assert!(migrate(&source, &output).is_err());
        assert_eq!(
            fs::read_to_string(outside.join("messages.json")).unwrap(),
            "keep"
        );
    }
}
