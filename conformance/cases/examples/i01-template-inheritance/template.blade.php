@extends('demo-layout')
@section('title', 'Lisbon')
@section('sidebar')
    @parent
    <p>City links</p>
@endsection
@section('content')
    <h1>{{ $name }}</h1>
@endsection
