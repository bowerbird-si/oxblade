# WPfmt decisions

- **2026-12-04, WPfmt.** The formatting bridge calls the optional Git dependency
  `laravel-rust-format-core`. Templates use Laravel's positional argument order for static
  replacements and the receiver as the subject for fluent calls. Plain formatting results are
  escaped by the usual echo rules. Explicit PHP byte helpers report an error when their result
  cannot be represented as UTF-8. `php::sprintf_bytes` exposes its bytes as a list of integers.
  PHP array results become lists when indices run from zero in order. Other arrays retain
  their keys and insertion order in the engine's string-keyed map.
- **2026-12-04, WPfmt.** Date values hold a Jiff zoned date-time and the render clock's reference
  instant. ISO inputs with an offset or named zone preserve it, and civil dates and times use UTC.
  Relative date operations use the environment's clock, or an explicit comparison date where
  Carbon accepts one. Calling a clock-dependent operation without a configured clock is a
  render error. Calendar operations return a new date and preserve its locale and reference instant.
  Number locale and precision are explicit template arguments, with English and USD defaults.
