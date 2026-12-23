import CryptoKit
import Darwin
import Foundation

struct MacReleaseVersion: Comparable, CustomStringConvertible {
    private let parts: [UInt32]

    init?(_ value: String) {
        let parts = value.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 3 else { return nil }
        let numbers = parts.compactMap { UInt32($0) }
        guard numbers.count == 3, numbers.map(String.init).joined(separator: ".") == value else { return nil }
        self.parts = numbers
    }

    var description: String { parts.map(String.init).joined(separator: ".") }

    static func < (lhs: Self, rhs: Self) -> Bool {
        lhs.parts.lexicographicallyPrecedes(rhs.parts)
    }
}

enum MacUpdateError: LocalizedError {
    case noFeed, invalidRelease, downloadFailed, checksumMismatch, invalidApp, cannotReplace, quitTimedOut
    case rollbackFailed(URL)

    var errorDescription: String? {
        switch self {
        case .noFeed: "This is a preview or local build. Install a numbered Lightspeed release to get in-app updates."
        case .invalidRelease: "GitHub did not return a supported Lightspeed release. Try again later."
        case .downloadFailed: "The release files could not be downloaded. Try again later."
        case .checksumMismatch: "The download does not match the release checksum. Nothing was installed."
        case .invalidApp: "The download is not a valid copy of this Lightspeed release. Nothing was installed."
        case .cannotReplace: "Lightspeed could not replace the app here. Move it to a writable Applications folder and try again."
        case .quitTimedOut: "Lightspeed did not quit. Nothing was installed."
        case .rollbackFailed(let backup): "The previous app is still at \(backup.path). Move it back to your Applications folder."
        }
    }
}

struct MacUpdate {
    static let repository = URL(string: "https://github.com/mariothapliyal/lightspeed-harness")!
    static let releases = repository.appendingPathComponent("releases")
    static let latest = releases.appendingPathComponent("latest")
    static let archiveName = "Lightspeed-Harness.zip"
    static let signatureName = archiveName + ".sig"
    static let appName = "Lightspeed Harness.app"
    static let updatePublicKeyInfoKey = "LightspeedUpdatePublicKey"

    static func pinnedPublicKey(of bundle: Bundle = .main) -> Curve25519.Signing.PublicKey? {
        guard let encoded = bundle.object(forInfoDictionaryKey: updatePublicKeyInfoKey) as? String else {
            return nil
        }
        let trimmed = encoded.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let raw = Data(base64Encoded: trimmed), raw.count == 32 else {
            return nil
        }
        return try? Curve25519.Signing.PublicKey(rawRepresentation: raw)
    }

    static func release(at url: URL, newerThan installed: MacReleaseVersion) throws -> MacReleaseVersion? {
        if url == releases { return nil }
        let prefix = releases.appendingPathComponent("tag").absoluteString + "/v"
        guard url.absoluteString.hasPrefix(prefix),
              let version = MacReleaseVersion(String(url.absoluteString.dropFirst(prefix.count))) else {
            throw MacUpdateError.invalidRelease
        }
        return version > installed ? version : nil
    }

    static func installedVersion(of bundle: Bundle) -> MacReleaseVersion? {
        guard bundle.object(forInfoDictionaryKey: "LightspeedReleaseBuild") as? Bool == true,
              pinnedPublicKey(of: bundle) != nil,
              let installed = bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String else {
            return nil
        }
        return MacReleaseVersion(installed)
    }

    static func check(installed: MacReleaseVersion) async throws -> MacReleaseVersion? {
        var request = URLRequest(url: latest, cachePolicy: .reloadIgnoringLocalCacheData)
        request.httpMethod = "HEAD"
        let (_, response) = try await URLSession.shared.data(for: request, delegate: ReleaseRedirects.stop)
        guard let http = response as? HTTPURLResponse, http.statusCode == 302,
              let location = http.value(forHTTPHeaderField: "Location"),
              let url = URL(string: location, relativeTo: latest)?.absoluteURL else {
            throw MacUpdateError.invalidRelease
        }
        return try release(at: url, newerThan: installed)
    }

    static func prepare(
        _ version: MacReleaseVersion,
        replacing app: URL,
        publicKey: Curve25519.Signing.PublicKey? = nil
    ) async throws -> URL {
        guard let key = publicKey ?? pinnedPublicKey(of: .main) else {
            throw MacUpdateError.invalidApp
        }
        let fm = FileManager.default
        let parent = app.deletingLastPathComponent()
        guard app.pathExtension == "app", fm.isWritableFile(atPath: parent.path) else {
            throw MacUpdateError.cannotReplace
        }
        let stage = parent.appendingPathComponent(".lightspeed-update-\(UUID().uuidString)", isDirectory: true)
        do {
            try fm.createDirectory(at: stage, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        } catch {
            throw MacUpdateError.cannotReplace
        }
        do {
            let release = releases.appendingPathComponent("download/v\(version)")
            let zip = try await download(release.appendingPathComponent(archiveName), to: stage)
            let checksum = try await download(release.appendingPathComponent(archiveName + ".sha256"), to: stage)
            let signature = try await download(release.appendingPathComponent(signatureName), to: stage)
            return try unpack(zip, checksum: checksum, signature: signature, publicKey: key, in: stage, version: version)
        } catch {
            try? fm.removeItem(at: stage)
            throw error
        }
    }

    private static func download(_ url: URL, to stage: URL) async throws -> URL {
        let (temp, response) = try await URLSession.shared.download(
            for: URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData), delegate: ReleaseRedirects.assets
        )
        defer { try? FileManager.default.removeItem(at: temp) }
        guard let http = response as? HTTPURLResponse, http.statusCode == 200 else {
            throw MacUpdateError.downloadFailed
        }
        let copy = stage.appendingPathComponent(url.lastPathComponent)
        try FileManager.default.moveItem(at: temp, to: copy)
        return copy
    }

    static func unpack(
        _ zip: URL,
        checksum: URL,
        signature: URL?,
        publicKey: Curve25519.Signing.PublicKey? = nil,
        in stage: URL,
        version: MacReleaseVersion
    ) throws -> URL {
        try verifyChecksum(of: zip, against: checksum)
        guard let key = publicKey ?? pinnedPublicKey(of: .main) else {
            throw MacUpdateError.invalidApp
        }
        try verifySignature(of: zip, against: signature, publicKey: key)
        let extracted = stage.appendingPathComponent("unpacked", isDirectory: true)
        try FileManager.default.createDirectory(at: extracted, withIntermediateDirectories: false)
        guard try run("/usr/bin/ditto", ["-x", "-k", zip.path, extracted.path]) else {
            throw MacUpdateError.invalidApp
        }
        let candidate = extracted.appendingPathComponent(appName, isDirectory: true)
        guard candidate.resolvingSymlinksInPath().path == candidate.path,
              let bundle = Bundle(url: candidate),
              bundle.bundleIdentifier == "com.lightspeedmetal.harness",
              bundle.object(forInfoDictionaryKey: "CFBundlePackageType") as? String == "APPL",
              bundle.object(forInfoDictionaryKey: "CFBundleExecutable") as? String == "LightspeedHarness",
              installedVersion(of: bundle) == version,
              try run("/usr/bin/codesign", ["--verify", "--deep", "--strict", candidate.path]) else {
            throw MacUpdateError.invalidApp
        }
        return candidate
    }

    static func verifySignature(
        of zip: URL,
        against signature: URL?,
        publicKey: Curve25519.Signing.PublicKey
    ) throws {
        guard let signature,
              let sigFile = try? FileHandle(forReadingFrom: signature) else {
            throw MacUpdateError.invalidApp
        }
        defer { try? sigFile.close() }
        let rawData: Data?
        do {
            rawData = try sigFile.read(upToCount: 512)
        } catch {
            throw MacUpdateError.invalidApp
        }
        guard let raw = rawData, raw.count < 512,
              let text = String(data: raw, encoding: .utf8)?
                  .trimmingCharacters(in: .whitespacesAndNewlines),
              let sigData = Data(base64Encoded: text),
              sigData.count == 64 else {
            throw MacUpdateError.invalidApp
        }
        let archiveData = try Data(contentsOf: zip, options: .mappedIfSafe)
        guard publicKey.isValidSignature(sigData, for: archiveData) else {
            throw MacUpdateError.invalidApp
        }
    }

    static func verifyChecksum(of zip: URL, against checksum: URL) throws {
        let checksumFile = try FileHandle(forReadingFrom: checksum)
        defer { try? checksumFile.close() }
        guard let data = try checksumFile.read(upToCount: 512), data.count < 512,
              let text = String(data: data, encoding: .utf8) else { throw MacUpdateError.checksumMismatch }
        let fields = text.split(whereSeparator: \.isWhitespace)
        guard fields.count == 2, fields[0].count == 64, fields[1] == archiveName else {
            throw MacUpdateError.checksumMismatch
        }

        let file = try FileHandle(forReadingFrom: zip)
        defer { try? file.close() }
        var hasher = SHA256()
        while let data = try file.read(upToCount: 1024 * 1024), !data.isEmpty { hasher.update(data: data) }
        let digest = hasher.finalize().map { String(format: "%02x", $0) }.joined()
        guard digest == fields[0].lowercased() else { throw MacUpdateError.checksumMismatch }
    }

    static func install(_ candidate: URL, over app: URL, relaunch: (URL) throws -> Void) throws {
        try swap(candidate, app)
        do {
            try relaunch(app)
        } catch {
            do { try swap(candidate, app) }
            catch { throw MacUpdateError.rollbackFailed(candidate) }
            throw error
        }
    }

    private static func swap(_ first: URL, _ second: URL) throws {
        guard renameatx_np(AT_FDCWD, first.path, AT_FDCWD, second.path, UInt32(RENAME_SWAP)) == 0 else {
            throw MacUpdateError.cannotReplace
        }
    }

    static func run(_ executable: String, _ arguments: [String]) throws -> Bool {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: executable)
        process.arguments = arguments
        try process.run()
        process.waitUntilExit()
        return process.terminationStatus == 0
    }
}

private final class ReleaseRedirects: NSObject, URLSessionTaskDelegate {
    static let stop = ReleaseRedirects(followAssets: false)
    static let assets = ReleaseRedirects(followAssets: true)
    private let followAssets: Bool

    private init(followAssets: Bool) { self.followAssets = followAssets }

    func urlSession(
        _ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void
    ) {
        let hosts = ["release-assets.githubusercontent.com", "objects.githubusercontent.com"]
        guard followAssets, let url = request.url, url.scheme == "https",
              let host = url.host, hosts.contains(host) else {
            completionHandler(nil)
            return
        }
        completionHandler(request)
    }
}
