import BackgroundTasks
import SwiftRs
import Tauri
import UIKit
import WebKit

@_silgen_name("futo_bg_sync_trigger")
private func futoBgSyncTrigger()

class BackgroundSyncPlugin: Plugin {
    private var taskIdentifier: String {
        let bundle = Bundle.main.bundleIdentifier ?? "com.futo.notes"
        return "\(bundle).bg-sync"
    }

    override func load(webview: WKWebView) {
        super.load(webview: webview)
        BGTaskScheduler.shared.register(
            forTaskWithIdentifier: taskIdentifier,
            using: nil
        ) { [weak self] task in
            self?.handle(task: task as! BGAppRefreshTask)
        }
    }

    @objc public func enable_background_sync(_ invoke: Invoke) {
        do {
            try submit()
            invoke.resolve()
        } catch {
            invoke.reject("BGTaskScheduler submit failed: \(error.localizedDescription)")
        }
    }

    @objc public func disable_background_sync(_ invoke: Invoke) {
        BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: taskIdentifier)
        invoke.resolve()
    }

    private func submit() throws {
        let request = BGAppRefreshTaskRequest(identifier: taskIdentifier)
        request.earliestBeginDate = Date(timeIntervalSinceNow: 60 * 60)
        try BGTaskScheduler.shared.submit(request)
    }

    private func handle(task: BGAppRefreshTask) {
        // Reschedule first so a crash in trigger doesn't kill the cadence.
        try? submit()

        task.expirationHandler = {
            // Best-effort: there's no cancellation channel into Rust yet.
            // Future: install a flag that the Rust async runner checks.
        }

        DispatchQueue.global(qos: .background).async {
            futoBgSyncTrigger()
            // The runner is fire-and-forget on the async runtime; we have
            // no completion signal yet, so we wait a short window for the
            // sync to make progress, then mark complete. iOS reclaims any
            // remaining time slot afterwards.
            Thread.sleep(forTimeInterval: 25)
            task.setTaskCompleted(success: true)
        }
    }
}

@_cdecl("init_plugin_futo_bg_sync")
func initPlugin() -> Plugin {
    return BackgroundSyncPlugin()
}

// Bridge symbols the Rust mobile.rs declares as extern "C".
@_cdecl("ios_bg_sync_enable")
public func iosBgSyncEnable() {
    // Submit on the main queue — BGTaskScheduler is documented as
    // thread-safe but we keep this serialized for clarity.
    DispatchQueue.main.async {
        let bundle = Bundle.main.bundleIdentifier ?? "com.futo.notes"
        let id = "\(bundle).bg-sync"
        let request = BGAppRefreshTaskRequest(identifier: id)
        request.earliestBeginDate = Date(timeIntervalSinceNow: 60 * 60)
        try? BGTaskScheduler.shared.submit(request)
    }
}

@_cdecl("ios_bg_sync_disable")
public func iosBgSyncDisable() {
    DispatchQueue.main.async {
        let bundle = Bundle.main.bundleIdentifier ?? "com.futo.notes"
        let id = "\(bundle).bg-sync"
        BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: id)
    }
}
