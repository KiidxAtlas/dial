import Foundation
import Security

// Use the login keychain (not necessarily the default keychain), and never serialize the private key.
let name = "Dial Local Signing"

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data("\(message)\n".utf8))
    exit(1)
}

func check(_ status: OSStatus, _ operation: String) {
    guard status == errSecSuccess else {
        let detail = SecCopyErrorMessageString(status, nil) as String? ?? "OSStatus \(status)"
        fail("\(operation): \(detail)")
    }
}

func loginKeychain() throws -> SecKeychain {
    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/usr/bin/security")
    process.arguments = ["login-keychain"]
    let output = Pipe()
    process.standardOutput = output
    try process.run()
    let path = String(decoding: output.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        .trimmingCharacters(in: CharacterSet.whitespacesAndNewlines.union(CharacterSet(charactersIn: "\"")))
    process.waitUntilExit()
    guard process.terminationStatus == 0, !path.isEmpty else { fail("Cannot locate the login keychain.") }
    var keychain: SecKeychain?
    check(SecKeychainOpen(path, &keychain), "Open login keychain")
    guard let keychain else { fail("Cannot open the login keychain.") }
    return keychain
}

func existingCertificate(in keychain: SecKeychain) -> SecCertificate? {
    let query: [String: Any] = [
        kSecClass as String: kSecClassCertificate,
        kSecMatchSubjectContains as String: name,
        kSecMatchSearchList as String: [keychain],
        kSecMatchLimit as String: kSecMatchLimitAll,
        kSecReturnRef as String: true,
    ]
    var result: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &result)
    if status == errSecItemNotFound { return nil }
    check(status, "Find existing login certificate")
    let matches = (result as? [SecCertificate] ?? []).filter {
        var commonName: CFString?
        return SecCertificateCopyCommonName($0, &commonName) == errSecSuccess && commonName as String? == name
    }
    guard matches.count <= 1 else { fail("Multiple certificates named '\(name)' in the login keychain; resolve them in Keychain Access.") }
    return matches.first
}

// Encode the fixed X.509 structure around the public key and sign it with Security.framework.
func der(_ tag: UInt8, _ body: Data) -> Data {
    var count = body.count
    var length: [UInt8] = []
    while count > 0 {
        length.insert(UInt8(truncatingIfNeeded: count), at: 0)
        count >>= 8
    }
    return Data([tag] + (body.count < 128 ? [UInt8(body.count)] : [0x80 | UInt8(length.count)] + length)) + body
}

func seq(_ parts: Data...) -> Data { der(0x30, parts.reduce(Data(), +)) }
func oid(_ bytes: UInt8...) -> Data { der(0x06, Data(bytes)) }
func bitString(_ data: Data) -> Data { der(0x03, Data([0]) + data) }

func createCertificate(in keychain: SecKeychain) -> SecCertificate {
    var codesign: SecTrustedApplication?
    check(SecTrustedApplicationCreateFromPath("/usr/bin/codesign", &codesign), "Identify codesign for key access")
    guard let codesign else { fail("Cannot identify codesign for key access.") }
    var access: SecAccess?
    check(SecAccessCreate(name as CFString, [codesign] as CFArray, &access), "Set access for the new signing key")
    guard let access else { fail("Cannot configure signing-key access.") }

    let attributes: [String: Any] = [
        kSecAttrKeyType as String: kSecAttrKeyTypeRSA,
        kSecAttrKeySizeInBits as String: 2048,
        kSecUseKeychain as String: keychain,
        kSecPrivateKeyAttrs as String: [
            kSecAttrIsPermanent as String: true,
            kSecAttrIsExtractable as String: false,
            kSecAttrLabel as String: name,
            kSecAttrAccess as String: access,
        ],
    ]
    var error: Unmanaged<CFError>?
    guard let key = SecKeyCreateRandomKey(attributes as CFDictionary, &error),
          let publicKey = SecKeyCopyPublicKey(key),
          let publicBytes = SecKeyCopyExternalRepresentation(publicKey, &error) else {
        fail("Create login signing key: \(String(describing: error?.takeRetainedValue()))")
    }

    let signatureAlgorithm = seq(oid(0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b), der(0x05, Data())) // sha256WithRSAEncryption
    let publicKeyAlgorithm = seq(oid(0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01), der(0x05, Data())) // rsaEncryption
    let subject = seq(der(0x31, seq(oid(0x55, 0x04, 0x03), der(0x0c, Data(name.utf8)))))
    let formatter = DateFormatter()
    formatter.locale = Locale(identifier: "en_US_POSIX")
    formatter.timeZone = TimeZone(secondsFromGMT: 0)
    func certificateTime(_ date: Date) -> Data {
        // RFC 5280 requires UTCTime before 2050 and GeneralizedTime thereafter.
        formatter.dateFormat = "yyyy"
        let utcTime = formatter.string(from: date) < "2050"
        formatter.dateFormat = utcTime ? "yyMMddHHmmss'Z'" : "yyyyMMddHHmmss'Z'"
        return der(utcTime ? 0x17 : 0x18, Data(formatter.string(from: date).utf8))
    }
    let now = Date()
    let start = certificateTime(now.addingTimeInterval(-300))
    let end = certificateTime(now.addingTimeInterval(10 * 365 * 86400))
    let serial = Data([1] + (0..<16).map { _ in UInt8.random(in: .min ... .max) })
    let extensions = der(0xa3, seq(
        // Key Usage: digitalSignature; Extended Key Usage: id-kp-codeSigning only.
        seq(oid(0x55, 0x1d, 0x0f), der(0x01, Data([0xff])), der(0x04, der(0x03, Data([7, 0x80])))),
        seq(oid(0x55, 0x1d, 0x25), der(0x04, seq(oid(0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x03))))
    ))
    let body = seq(der(0xa0, der(0x02, Data([2]))), der(0x02, serial), signatureAlgorithm,
                   subject, seq(start, end), subject, seq(publicKeyAlgorithm, bitString(publicBytes as Data)), extensions)
    guard let signature = SecKeyCreateSignature(key, .rsaSignatureMessagePKCS1v15SHA256, body as CFData, &error),
          let certificate = SecCertificateCreateWithData(nil, seq(body, signatureAlgorithm, bitString(signature as Data)) as CFData) else {
        fail("Create self-signed certificate: \(String(describing: error?.takeRetainedValue()))")
    }
    check(SecCertificateAddToKeychain(certificate, keychain), "Add certificate to login keychain")
    print("Created '\(name)' in the login keychain.")
    return certificate
}

let keychain = try loginKeychain()
let certificate = existingCertificate(in: keychain) ?? createCertificate(in: keychain)
var identity: SecIdentity?
check(SecIdentityCreateWithCertificate(keychain, certificate, &identity), "Find the private key for '\(name)'")
guard let policy = SecPolicyCreateWithProperties(kSecPolicyAppleCodeSigning, nil) else {
    fail("Cannot create the code-signing trust policy.")
}
func isTrustedForCodeSigning() -> Bool {
    var trust: SecTrust?
    check(SecTrustCreateWithCertificates(certificate, policy, &trust), "Check code-signing trust")
    guard let trust else { fail("Cannot evaluate the code-signing certificate.") }
    return SecTrustEvaluateWithError(trust, nil)
}
if !isTrustedForCodeSigning() {
    var previous: CFArray?
    let status = SecTrustSettingsCopyTrustSettings(certificate, .user, &previous)
    if status != errSecItemNotFound && status != errSecNoTrustSettings { check(status, "Read user trust settings") }
    let codeSigning: [String: Any] = [
        kSecTrustSettingsPolicy: policy,
        kSecTrustSettingsResult: SecTrustSettingsResult.trustRoot.rawValue,
    ]
    print("Requesting code-signing trust for '\(name)'. macOS may ask for your password.")
    check(SecTrustSettingsSetTrustSettings(certificate, .user, ((previous as? [Any] ?? []) + [codeSigning]) as CFArray),
          "Set user code-signing trust")
    guard isTrustedForCodeSigning() else { fail("'\(name)' is still not trusted for code signing.") }
}
print("'\(name)' is ready for local code signing.")
