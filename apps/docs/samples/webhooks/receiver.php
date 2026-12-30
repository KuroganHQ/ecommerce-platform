<?php

const MAX_AGE_SECONDS = 300;

function is_genuine(string $header, string $rawBody, string $secret): bool
{
    if (!preg_match('/^t=(\d+),v1=([0-9a-f]{64})$/D', $header, $parts)) {
        return false;
    }
    [, $time, $signature] = $parts;
    if (abs(time() - (int) $time) > MAX_AGE_SECONDS) {
        return false;
    }
    return hash_equals(hash_hmac('sha256', "$time.$rawBody", $secret), $signature);
}

$secret = getenv('WEBHOOK_SECRET') ?: throw new RuntimeException('Set WEBHOOK_SECRET');
$rawBody = file_get_contents('php://input');

if (!is_genuine($_SERVER['HTTP_X_SIGNATURE'] ?? '', $rawBody, $secret)) {
    http_response_code(401);
    exit;
}
$event = json_decode($rawBody, true, flags: JSON_THROW_ON_ERROR);
error_log($_SERVER['HTTP_X_WEBHOOK_ID'] . ' ' . $event['type'] . ' ' . json_encode($event['data']));
http_response_code(204);
