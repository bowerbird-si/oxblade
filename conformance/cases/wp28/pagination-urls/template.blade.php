{{ $cities->appends(['q'=>'hello world','x'=>'a&b'])->url(2) }}
{{ $cities->appends('q', 'changed')->fragment('top')->url(3) }}
{{ $cities->fragment() }}
{{ $cities->links('links', ['tag' => 'A&B']) }}
