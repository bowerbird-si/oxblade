{{ collect(['person' => ['name' => 'Ada', 'internal' => 'staff']])->except('person.internal') }}
{{ collect(['person.internal' => 'literal', 'person' => ['name' => 'Ada', 'internal' => 'staff']])->except('person.internal') }}
{{ collect(['person' => ['name' => 'Ada', 'internal' => 'staff']])->only('person.internal') }}
{{ collect(['person.internal' => 'literal', 'person' => ['name' => 'Ada', 'internal' => 'staff']])->only('person.internal') }}
{{ collect(['person' => ['internal' => 'staff']])->get('person.internal', 'missing') }}|{{ collect(['person' => ['internal' => 'staff']])->has('person.internal') ? 'present' : 'absent' }}
