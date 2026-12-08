//! Restricted compilation driver: sealed Blade lexer + parser + line index.

use std::sync::Arc;

use crate::{
    compile::Program,
    lexer::{self, DirectiveTable},
    parser,
    span::FileId,
};

use super::{
    budget::CompileMeter,
    diag::{LineIndex, RestrictedFailure},
};

/// Fixed file identifier for all restricted inline templates.
pub(crate) const INLINE_FILE_ID: FileId = FileId(0);

/// Compiles inline template source under the phase C meter using only built-in Blade
/// syntax recognition (zero custom directives, zero transforms, zero loader calls,
/// zero executable side tables).
pub(crate) fn compile_restricted(
    source: &str,
    meter: &mut CompileMeter,
) -> Result<(Arc<Program>, Arc<LineIndex>), RestrictedFailure> {
    let directives = DirectiveTable::default();
    let tokens = lexer::lex_restricted(INLINE_FILE_ID, source, &directives, meter)?;
    let template = parser::parse_restricted(INLINE_FILE_ID, source, &tokens, meter)?;
    // Token vector is dropped here; its teardown was prepaid as each token was debited.
    drop(tokens);
    let lines = LineIndex::build(source, meter)?;
    meter.charge_owned(size_of::<Program>(), 4, Some(0))?;
    let program = Arc::new(Program::from_restricted_template(template));
    Ok((program, Arc::new(lines)))
}
