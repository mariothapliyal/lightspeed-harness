// Stands in for Apple's UniformTypeIdentifiers on Linux, for scripts/check_swift.sh only.
import Foundation

public struct UTType: Sendable, Equatable {
    public let preferredMIMEType: String?

    public init?(filenameExtension: String) {
        let known = ["csv": "text/csv", "md": "text/markdown", "txt": "text/plain", "json": "application/json",
                     "pdf": "application/pdf", "png": "image/png", "jpg": "image/jpeg", "jpeg": "image/jpeg",
                     "html": "text/html", "webarchive": "application/x-webarchive", "zip": "application/zip",
                     "webp": "image/webp", "gif": "image/gif"]
        preferredMIMEType = known[filenameExtension.lowercased()]
    }
}
