<?php
/* Local daemon fixture. Record requests so the tests can verify cookie scope, request bodies and streaming. */
$dir = (string)getenv('PSU_TEST_DIR');
$headers = function_exists('getallheaders') ? getallheaders() : [];
$body = file_get_contents('php://input');
file_put_contents($dir . '/upstream.jsonl', json_encode(['method' => $_SERVER['REQUEST_METHOD'], 'uri' => $_SERVER['REQUEST_URI'],
    'headers' => $headers, 'body' => $body, 'files' => array_map(fn($f) => ['name' => $f['name'], 'size' => $f['size']], $_FILES),
    'post' => $_POST]) . "\n", FILE_APPEND);

$path = parse_url($_SERVER['REQUEST_URI'], PHP_URL_PATH);
$cookie = $path === '/api/logout' ? '; Max-Age=0' : 'test-session';
header('Set-Cookie: polyseat_session=' . $cookie . '; Path=/; HttpOnly; Secure; SameSite=Strict');
header('X-Daemon-Secret: should-not-pass');
if ($path === '/') {
    header('Content-Type: text/html; charset=utf-8');
    echo '<!doctype html><html><head><link rel="stylesheet" href="/style.css"></head><body><h1>Polyseat</h1>'
       . '<script src="/app.js"></script></body></html>';
} elseif ($path === '/app.js') {
    header('Content-Type: text/javascript');
    echo 'api("GET", "/api/state");';
} elseif ($path === '/style.css') {
    header('Content-Type: text/css');
    echo 'body{color:red}';
} elseif ($path === '/api/events') {
    while (ob_get_level() > 0) { ob_end_clean(); } // a php.ini with output_buffering would hold the events back here, not in the proxy
    header('Content-Type: text/event-stream');
    header('Cache-Control: no-cache');
    echo "event: hello\ndata: {}\n\n";
    flush();
    usleep(700000);
    echo "event: change\ndata: {}\n\n";
    flush();
} elseif ($path === '/api/missing') {
    http_response_code(404);
    header('Content-Type: application/json');
    echo '{"error":"nope"}';
} else {
    header('Content-Type: application/json');
    echo json_encode(['path' => $path, 'query' => $_SERVER['QUERY_STRING'] ?? '', 'method' => $_SERVER['REQUEST_METHOD'], 'body' => $body]);
}
