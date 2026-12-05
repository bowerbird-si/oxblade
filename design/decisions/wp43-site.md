# WP43 — Stable directive and component opener sites

Inline, eager block and lazy block function callbacks can read an owned `Site`
from `DirectiveContext::site()`. It identifies the opener, not the invocation
or closer. Loop iterations share a key. Includes and components use their own
view identity, and standalone and inline execution of a region share the
enclosing view's identity.

Class and prefix component callbacks get the calling tag's opener through
`ComponentContext::site()`, including for namespaced tags, aliases and
`<x-dynamic-component>`. Direct calls from Rust via
`Environment::render_component` have no tag and return `None`.

The key is the full lowercase hexadecimal BLAKE3 digest of the following
byte sequence:

1. The ASCII domain tag `oxblade:directive-site:v1`.
2. The loader name, as a little-endian 64-bit byte length followed by UTF-8 bytes.
   Use the diagnostic name if there is no loader key, as with `render_str` or
   generated component templates. Anonymous lookup can also return a source
   without revealing its loader key.
3. The opener's starting byte offset in the compiled source as a little-endian
   32-bit integer, including any preprocessing or compile-time expansion.
4. The 32-byte BLAKE3 digest of the original source text, before source hooks.

The key does not include the render-local file ID, data, callback identity or
registration kind. Any source edit can change the key, even if the opener did
not move. Source hooks that move an opener can also change the key. Consumers
treat the key as opaque and should not use it to identify an opener across
different template revisions.

The renderer derives sites on request from the active view's identity and the
existing node span. It hashes the source at most once per active view. The
compile cache key, template syntax and rendering output do not change.
