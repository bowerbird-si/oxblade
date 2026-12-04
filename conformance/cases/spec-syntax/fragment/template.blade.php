<ul id="results">
    @fragment('results')
        @foreach ($users as $user)
            <li>{{ $user->name }}</li>
        @endforeach
    @endfragment
</ul>
