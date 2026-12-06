{{ abs(-$amount) }}|{{ floor($amount / 2) }}|{{ ceil($amount / 2) }}
@php($amount = $needle)
{{ collect([1, 2])->reject(+$amount)->count() }}
