// Writes the vector Magnitor's data/src/screen.rs tests its sealing against
// (`the_phones_cryptokit_opens_what_ring_seals`): two P-256 keys from CryptoKit, as
// modules/apple/MacWindow.swift makes the phone's, their ECDH secret, the key both derive, and two
// records sealed as the Mac seals them (an INFO, then a FRAME). It first opens them as the view does,
// so a vector that CryptoKit can't read is never written.
//   swift tools/window-interop.swift > ../data/src/window-interop.json
import CryptoKit
import Foundation

let salt = Data("magnitor-window-v1".utf8)
let phone = P256.KeyAgreement.PrivateKey()
let mac = P256.KeyAgreement.PrivateKey()
let phonePub = phone.publicKey.x963Representation
let macPub = mac.publicKey.x963Representation
let secret = try phone.sharedSecretFromKeyAgreement(with: mac.publicKey)
let key = secret.hkdfDerivedSymmetricKey(using: SHA256.self, salt: salt, sharedInfo: phonePub + macPub, outputByteCount: 32)

func nonce(_ n: UInt64) -> AES.GCM.Nonce {
    var be = n.bigEndian
    return try! AES.GCM.Nonce(data: Data(count: 4) + Data(bytes: &be, count: 8))
}

/// A record as screen.rs's `Sealer::seal` writes it: its length, then the kind and body sealed.
func seal(_ n: UInt64, _ kind: UInt8, _ body: Data) -> Data {
    let box = try! AES.GCM.seal(Data([kind]) + body, using: key, nonce: nonce(n))
    let sealed = box.ciphertext + box.tag
    var length = UInt32(sealed.count).bigEndian
    return Data(bytes: &length, count: 4) + sealed
}

/// As MacWindow.swift's `Link.open`.
func open(_ n: UInt64, _ record: Data) -> Data? {
    let sealed = record.dropFirst(4)
    guard let box = try? AES.GCM.SealedBox(nonce: nonce(n), ciphertext: sealed.prefix(sealed.count - 16), tag: sealed.suffix(16)) else { return nil }
    return try? AES.GCM.open(box, using: key)
}

let info = Data(#"{"name":"Notes","width":1600,"height":1000}"#.utf8)
let frame = Data([0xff, 0xd8, 0xff, 0xe0, 1, 2, 3, 0xff, 0xd9])
let records = [seal(0, 1, info), seal(1, 2, frame)]
guard open(0, records[0]) == Data([1]) + info, open(1, records[1]) == Data([2]) + frame, open(0, records[1]) == nil else {
    FileHandle.standardError.write(Data("CryptoKit couldn't open its own records\n".utf8))
    exit(1)
}

let hex = { (d: Data) in d.map { String(format: "%02x", $0) }.joined() }
let out: [String: Any] = [
    "phone": hex(phonePub),
    "mac": hex(macPub),
    "secret": secret.withUnsafeBytes { hex(Data($0)) },
    "key": key.withUnsafeBytes { hex(Data($0)) },
    "info": String(decoding: info, as: UTF8.self),
    "frame": hex(frame),
    "records": records.map(hex),
]
let json = try JSONSerialization.data(withJSONObject: out, options: [.prettyPrinted, .sortedKeys])
print(String(decoding: json, as: UTF8.self))
