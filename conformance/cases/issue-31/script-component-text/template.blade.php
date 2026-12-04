<script>
    let code = `<x-item.detail\n    value="${epc}"`;
    let unfinished = `<x-item.detail value="${epc}"`;
    let malformed = `<x-item.detail ?"value" />`;
    let rendered = `<x-item.detail />`;
    let greeting = "{{ $greeting }}";
</script>
