// Plays the browser and its push service. It subscribes, takes messages, and opens them with the
// cryptography of node, which has no code in common with the one under test.
//
// It prints one line of JSON for the subscription and one for each message. The last part of the
// path is the status it answers with.

import { createDecipheriv, createECDH, createPublicKey, hkdfSync, randomBytes, verify } from 'node:crypto'
import { createServer } from 'node:http'

const browser = createECDH('prime256v1')
browser.generateKeys()
const auth = randomBytes(16)

const say = (value) => process.stdout.write(JSON.stringify(value) + '\n')
const hkdf = (secret, salt, info, length) => Buffer.from(hkdfSync('sha256', secret, salt, info, length))

// RFC 8291 and RFC 8188 from the receiving end.
function open(body) {
  const salt = body.subarray(0, 16)
  const recordSize = body.readUInt32BE(16)
  const sender = body.subarray(21, 21 + body[20])
  const record = body.subarray(21 + body[20])
  if (record.length > recordSize) throw new Error('more than one record')

  const info = Buffer.concat([Buffer.from('WebPush: info\0'), browser.getPublicKey(), sender])
  const secret = hkdf(browser.computeSecret(sender), auth, info, 32)
  const key = hkdf(secret, salt, 'Content-Encoding: aes128gcm\0', 16)
  const nonce = hkdf(secret, salt, 'Content-Encoding: nonce\0', 12)
  const cipher = createDecipheriv('aes-128-gcm', key, nonce)
  cipher.setAuthTag(record.subarray(-16))
  const padded = Buffer.concat([cipher.update(record.subarray(0, -16)), cipher.final()])

  const end = padded.findLastIndex((byte) => byte !== 0)
  if (padded[end] !== 2) throw new Error('this is not marked as the last record')
  return padded.subarray(0, end)
}

// RFC 8292 from the side of the push service, which knows nothing but the header.
function identify(authorization) {
  const [, token, key] = /^vapid t=([\w-]+\.[\w-]+\.[\w-]+), k=([\w-]+)$/.exec(authorization)
  const point = Buffer.from(key, 'base64url')
  if (point.length !== 65 || point[0] !== 4) throw new Error('k is not an uncompressed point')
  const publicKey = createPublicKey({
    format: 'jwk',
    key: {
      kty: 'EC',
      crv: 'P-256',
      x: point.toString('base64url', 1, 33),
      y: point.toString('base64url', 33),
    },
  })
  const [header, claims, signature] = token.split('.')
  const good = verify(
    'sha256',
    Buffer.from(`${header}.${claims}`),
    { key: publicKey, dsaEncoding: 'ieee-p1363' },
    Buffer.from(signature, 'base64url'),
  )
  if (!good) throw new Error('the signature is wrong')
  const parse = (part) => JSON.parse(Buffer.from(part, 'base64url').toString())
  return { key, header: parse(header), claims: parse(claims) }
}

const server = createServer(async (request, response) => {
  const parts = []
  for await (const part of request) parts.push(part)
  const body = Buffer.concat(parts)
  const { method, url, headers } = request
  const report = { method, url, headers, size: body.length }
  try {
    report.vapid = identify(headers.authorization)
    report.payload = open(body).toString('base64url')
  } catch (error) {
    report.error = String(error)
  }
  say(report)
  response.writeHead(Number(url.split('/').pop()), { 'Content-Type': 'text/plain' })
  response.end('first line\nsecond line\n')
})

server.listen(0, '127.0.0.1', () => {
  say({
    port: server.address().port,
    p256dh: browser.getPublicKey('base64url'),
    auth: auth.toString('base64url'),
  })
})
