<x-mail::layout>
<x-slot:header>
<x-mail::header url="https://example.test">
Laravel
</x-mail::header>
</x-slot:header>

{!! $body !!}

<x-mail::button url="https://example.test/a?x=1&amp;y=2">Primary</x-mail::button>

<x-mail::button url="https://example.test/success" color="success" align="left">Green</x-mail::button>

<x-mail::button url="https://example.test/error" color="error" align="right">Red</x-mail::button>

<x-mail::button url="https://example.test/blue" color="blue">Blue</x-mail::button>

<x-mail::button url="https://example.test/green" color="green">Legacy green</x-mail::button>

<x-mail::button url="https://example.test/red" color="red">Legacy red</x-mail::button>

<x-mail::button url="https://example.test/primary" color="primary">Explicit primary</x-mail::button>

<x-mail::panel>
**Panel** with [a link](https://example.test).

Last paragraph.
</x-mail::panel>

<x-mail::table>
| Left | Center | Right |
| :--- | :----: | ----: |
| é    | **2**  | 3     |
</x-mail::table>

<x-slot:subcopy>
<x-mail::subcopy>
Trouble? Copy [this link](https://example.test/support).
</x-mail::subcopy>
</x-slot:subcopy>

<x-slot:footer>
<x-mail::footer>
© Oxblade &amp; Co. [Help](https://example.test/help)
</x-mail::footer>
</x-slot:footer>
</x-mail::layout>
