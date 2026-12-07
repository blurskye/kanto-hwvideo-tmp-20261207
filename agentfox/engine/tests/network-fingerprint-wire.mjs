import assert from "node:assert/strict";

// Preserve every deterministic field, including bodies of unrecognized extensions.
class Reader {
  constructor(bytes) {
    this.bytes = bytes;
    this.offset = 0;
  }
  get done() { return this.offset === this.bytes.length; }
  take(length) {
    assert(this.offset + length <= this.bytes.length, "truncated wire field");
    const data = this.bytes.subarray(this.offset, this.offset + length);
    this.offset += length;
    return data;
  }
  number(width) { return this.take(width).readUIntBE(0, width); }
  vector(width) { return new Reader(this.take(this.number(width))); }
  list(read) {
    const values = [];
    while (!this.done) values.push(read(this));
    return values;
  }
  hex() { return this.take(this.bytes.length - this.offset).toString("hex"); }
}

// RFC 8701 codepoints are chosen randomly; preserve their slots and lengths.
const grease = value => (value >> 8) === (value & 255) && (value & 15) === 10;
const code = value => grease(value) ? "GREASE" : value;
const vectorOfNumbers = (r, lengthWidth, itemWidth, detectGrease = false) =>
  r.vector(lengthWidth).list(item => {
    const value = item.number(itemWidth);
    return detectGrease ? code(value) : value;
  });

function extension(type, data) {
  switch (type) {
    case 0: // server_name
      return data.vector(2).list(r => ({ type: r.number(1), name: Buffer.from(r.vector(2).hex(), "hex").toString("latin1") }));
    case 10: // supported_groups
    case 13: // signature_algorithms
    case 34: // delegated_credentials
    case 50: // signature_algorithms_cert
      return vectorOfNumbers(data, 2, 2, true);
    case 11: // ec_point_formats
    case 45: // psk_key_exchange_modes
      return vectorOfNumbers(data, 1, 1);
    case 16: // ALPN
      return data.vector(2).list(r => {
        const protocol = r.vector(1);
        if (protocol.bytes.length === 2 && grease(protocol.bytes.readUInt16BE())) return "GREASE";
        return protocol.bytes.toString("latin1");
      });
    case 27: // compress_certificate
      return vectorOfNumbers(data, 1, 2, true);
    case 28: // record_size_limit
      return data.number(2);
    case 43: // supported_versions
      return vectorOfNumbers(data, 1, 2, true);
    case 51: // key_share
      return data.vector(2).list(r => ({ group: code(r.number(2)), bytes: r.vector(2).bytes.length }));
    case 0xfe0d: { // encrypted_client_hello (only GREASE expected without HTTPS RR/ECHConfig)
      const helloType = data.number(1);
      assert.equal(helloType, 0, "expected ECH outer form");
      const kdf = data.number(2);
      const aead = data.number(2);
      data.number(1); // NSS GREASE config id is random.
      // NSS also randomly selects AES-128-GCM or ChaCha20 for GREASE.
      return { helloType, kdf, aead: [1, 3].includes(aead) ? "NSS GREASE 1 or 3" : aead,
        encBytes: data.vector(2).bytes.length, payloadBytes: data.vector(2).bytes.length };
    }
    default:
      if (grease(type)) {
        const bytes = data.bytes.length;
        data.hex();
        return { bytes };
      }
      return data.hex(); // Includes exact padding (SNI is identical).
  }
}

export function clientHelloReader() {
  const records = [];
  let network = Buffer.alloc(0);
  let handshake = Buffer.alloc(0);
  return chunk => {
    network = Buffer.concat([network, chunk]);
    while (network.length >= 5) {
      const size = network.readUInt16BE(3);
      assert(size > 0 && size <= 16384, "invalid TLS plaintext record length");
      if (network.length < 5 + size) break;
      assert.equal(network[0], 22, "expected a TLS handshake record");
      records.push({ version: network.readUInt16BE(1), bytes: size });
      handshake = Buffer.concat([handshake, network.subarray(5, 5 + size)]);
      network = network.subarray(5 + size);
      if (handshake.length < 4) continue;
      assert.equal(handshake[0], 1, "expected ClientHello as first TLS handshake");
      const length = handshake.readUIntBE(1, 3);
      assert(length <= 128 * 1024, "ClientHello inspection limit exceeded");
      if (handshake.length < 4 + length) continue;

      const hello = new Reader(handshake.subarray(4, 4 + length));
      const legacyVersion = hello.number(2);
      hello.take(32); // random
      const sessionIdBytes = hello.vector(1).bytes.length;
      const cipherSuites = vectorOfNumbers(hello, 2, 2, true);
      const compression = vectorOfNumbers(hello, 1, 1);
      const extensions = hello.vector(2).list(r => {
        const type = r.number(2);
        const data = r.vector(2);
        const value = extension(type, data);
        assert(data.done, `trailing bytes in TLS extension ${type}`);
        return { type: code(type), bytes: data.bytes.length, value };
      });
      assert(hello.done, "trailing bytes in ClientHello");
      return { records, legacyVersion, sessionIdBytes, cipherSuites, compression, extensions };
    }
  };
}

const h2Magic = Buffer.from("PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n");
function priority(r) {
  const dependency = r.number(4);
  return { dependency: dependency & 0x7fffffff, exclusive: (dependency >>> 31) !== 0, weight: r.number(1) + 1 };
}

export function h2PrefaceReader() {
  let buffer = Buffer.alloc(0);
  let magic = false;
  let headerStream;
  const frames = [];
  return chunk => {
    buffer = Buffer.concat([buffer, chunk]);
    if (!magic) {
      if (buffer.length < h2Magic.length) return;
      assert(buffer.subarray(0, h2Magic.length).equals(h2Magic), "missing HTTP/2 magic");
      buffer = buffer.subarray(h2Magic.length);
      magic = true;
    }
    while (buffer.length >= 9) {
      const size = buffer.readUIntBE(0, 3);
      assert(size <= 16384 && frames.length < 100, "HTTP/2 flight inspection limit exceeded");
      if (buffer.length < 9 + size) break;
      const [type, flags] = buffer.subarray(3, 5);
      const stream = buffer.readUInt32BE(5) & 0x7fffffff;
      const r = new Reader(buffer.subarray(9, 9 + size));
      buffer = buffer.subarray(9 + size);
      const frame = { type, flags, stream, bytes: size };
      if (headerStream !== undefined) assert(type === 9 && stream === headerStream, "missing CONTINUATION");
      switch (type) {
        case 1: // HEADERS
          assert(stream > 0, "HEADERS on stream zero");
          headerStream = stream;
          if (flags & 8) frame.padding = r.number(1);
          if (flags & 32) frame.priority = priority(r);
          // Node's HTTP/2 decoder records actual header names/values in wire order.
          r.take(r.bytes.length - r.offset - (frame.padding ?? 0));
          if (frame.padding) frame.paddingData = r.hex();
          break;
        case 2: // PRIORITY
          frame.priority = priority(r);
          break;
        case 4: // SETTINGS
          frame.settings = r.list(setting => [setting.number(2), setting.number(4)]);
          break;
        case 8: // WINDOW_UPDATE
          frame.increment = r.number(4) & 0x7fffffff;
          break;
        case 9: // CONTINUATION
          assert.equal(stream, headerStream, "unexpected CONTINUATION");
          r.hex();
          break;
        default:
          frame.payload = r.hex(); // Includes PRIORITY_UPDATE if present.
      }
      assert(r.done, `trailing data in HTTP/2 frame ${type}`);
      frames.push(frame);
      if ((type === 1 || type === 9) && (flags & 4)) {
        assert.equal(frames[0].type, 4, "client preface must start with SETTINGS");
        assert(frames[0].settings.length, "empty initial SETTINGS");
        return { frames, headerStream };
      }
    }
  };
}
