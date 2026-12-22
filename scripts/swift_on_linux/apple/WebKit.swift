// Stands in for Apple's WebKit on Linux, to check types only. Nothing here runs. See README.md.
//
// Apple's delegate protocols are all optional methods, which Linux cannot declare, so the app's own delegate
// methods are not checked against them.
@_exported import AppKit
@_exported import FoundationNetworking

@MainActor public class WKWebView: NSView {
    public init(frame: CGRect, configuration: WKWebViewConfiguration) { super.init(frame: frame) }
    public weak var navigationDelegate: (any WKNavigationDelegate)?
    public var configuration: WKWebViewConfiguration { WKWebViewConfiguration() }
    @discardableResult public func load(_ request: URLRequest) -> WKNavigation? { nil }
    public func stopLoading() {}
    public func callAsyncJavaScript(
        _ body: String, arguments: [String: Any] = [:], in frame: WKFrameInfo? = nil, contentWorld: WKContentWorld
    ) async throws -> Any? { nil }
}
@MainActor public class WKWebViewConfiguration: NSObject {
    public var websiteDataStore = WKWebsiteDataStore.nonPersistent()
    public var userContentController = WKUserContentController()
    public func setURLSchemeHandler(_ handler: (any WKURLSchemeHandler)?, forURLScheme scheme: String) {}
}
@MainActor public class WKWebsiteDataStore: NSObject {
    public static func nonPersistent() -> WKWebsiteDataStore { WKWebsiteDataStore() }
}
@MainActor public class WKUserContentController: NSObject {
    public func add(_ handler: any WKScriptMessageHandler, name: String) {}
    public func removeScriptMessageHandler(forName name: String) {}
    public func addUserScript(_ script: WKUserScript) {}
}
public enum WKUserScriptInjectionTime: Sendable { case atDocumentStart, atDocumentEnd }
@MainActor public class WKUserScript: NSObject {
    public init(source: String, injectionTime: WKUserScriptInjectionTime, forMainFrameOnly: Bool) {}
}
@MainActor public class WKContentWorld: NSObject { public static let page = WKContentWorld() }

@MainActor public class WKNavigation: NSObject {}
@MainActor public class WKFrameInfo: NSObject {
    public var isMainFrame: Bool { true }
    public var request: URLRequest { fatalError() }
}
@MainActor public class WKNavigationAction: NSObject {
    public var request: URLRequest { fatalError() }
    public var sourceFrame: WKFrameInfo { WKFrameInfo() }
    public var targetFrame: WKFrameInfo? { nil }
    public var shouldPerformDownload: Bool { false }
}
public enum WKNavigationActionPolicy: Sendable { case allow, cancel, download }
@MainActor public class WKDownload: NSObject { public weak var delegate: (any WKDownloadDelegate)? }
@MainActor public class WKScriptMessage: NSObject {
    public var body: Any { 0 }
    public var frameInfo: WKFrameInfo { WKFrameInfo() }
    public var webView: WKWebView? { nil }
}

@MainActor public protocol WKNavigationDelegate: NSObjectProtocol {}
@MainActor public protocol WKDownloadDelegate: NSObjectProtocol {}
@MainActor public protocol WKScriptMessageHandler: NSObjectProtocol {
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage)
}
@MainActor public protocol WKURLSchemeHandler: NSObjectProtocol {
    func webView(_ webView: WKWebView, start task: any WKURLSchemeTask)
    func webView(_ webView: WKWebView, stop task: any WKURLSchemeTask)
}
@MainActor public protocol WKURLSchemeTask: NSObjectProtocol {
    var request: URLRequest { get }
    func didReceive(_ response: URLResponse)
    func didReceive(_ data: Data)
    func didFinish()
    func didFailWithError(_ error: any Error)
}
