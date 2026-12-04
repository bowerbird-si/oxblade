@auth<a href="/profile">{{ auth()->user()->name }}</a>@else<a href="/login">Sign in</a>@endauth
@guest<p>Guests see the summary only.</p>@endguest
@can('edit-city')<a href="/admin/places/lisbon">Edit</a>@endcan
@cannot('delete-city')<span>Can't delete</span>@endcannot
