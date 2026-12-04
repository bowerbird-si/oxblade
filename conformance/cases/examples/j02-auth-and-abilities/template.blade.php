@auth<a href="/me">{{ auth()->user()->name }}</a>@else<a href="/login">Sign in</a>@endauth
@guest<p>Guests see the summary only.</p>@endguest
@can('edit-city')<a href="/admin/cities/lisbon">Edit</a>@endcan
@cannot('delete-city')<span>Can't delete</span>@endcannot
