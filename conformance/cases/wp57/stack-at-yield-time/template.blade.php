@extends('layout')@section('body')<first>@stack('scripts','none')</first>@push('scripts'){{ 'A' }}@endpush
@prepend('scripts'){{ 'X' }}@endprepend
@include('child')@push('scripts'){{ 'C' }}@endpush
@endsection