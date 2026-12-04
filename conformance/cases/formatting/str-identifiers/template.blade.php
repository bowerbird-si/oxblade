<p>{{ strlen(Str::random(0)).'|'.strlen(Str::password(12)) }}</p>
<p>{{ json_encode([Str::isUuid((string) Str::uuid(), 4), Str::isUuid((string) Str::uuid7(now()), 7), Str::isUuid((string) Str::orderedUuid(), 4), Str::isUlid((string) Str::ulid(now()))]) }}</p>
