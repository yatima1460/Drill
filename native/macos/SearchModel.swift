import AppKit
import Combine
import CoreFoundation

enum SearchMode: String, CaseIterable {
    case files = "Files"
    case apps = "Apps"
}

struct SearchRow: Identifiable {
    var id: Data { path }
    let url: URL
    let path: Data
    let name: String
    let rank: UInt8
    let isDirectory: Bool
    let size: UInt64?
    let modifiedSeconds: Int64?
    let modifiedNanos: UInt32

    var displayPath: String { String(decoding: path, as: UTF8.self) }
    var parentBytes: Data.SubSequence {
        guard let slash = path.lastIndex(of: 0x2f) else { return path.prefix(0) }
        return path.prefix(upTo: slash == path.startIndex ? path.index(after: slash) : slash)
    }
    var parentPath: String { String(decoding: parentBytes, as: UTF8.self) }

    var sizeText: String {
        guard let size else { return "?" }
        if size == 0 { return isDirectory ? "" : "Empty" }
        if size < 1024 { return "1 KB" }
        var value = Double(size) / 1024
        for unit in ["KB", "MB", "GB", "TB", "PB"] {
            if value < 1024 { return String(format: "%.0f %@", value, unit) }
            value /= 1024
        }
        return String(format: "%.1f EB", value)
    }

    var dateText: String {
        guard let modifiedSeconds, (-8_334_601_228_800...8_210_266_876_799).contains(modifiedSeconds)
        else { return "?" }
        var seconds = time_t(modifiedSeconds)
        var fields = tm()
        guard localtime_r(&seconds, &fields) != nil else { return "?" }
        let year = fields.tm_year + 1900
        let prefix = String(format: (0...9999).contains(year) ? "%04d" : "%+05d", year)
        return prefix + String(format: "/%02d/%02d %02d:%02d:%02d", fields.tm_mon + 1,
                               fields.tm_mday, fields.tm_hour, fields.tm_min, fields.tm_sec)
    }
}

enum ResultColumn: String, CaseIterable {
    case name = "Name", path = "Path", size = "Size", date = "Date"

    func text(for row: SearchRow) -> String {
        switch self {
        case .name: return row.name
        case .path: return row.parentPath
        case .size: return row.sizeText
        case .date: return row.dateText
        }
    }
}

struct ResultSort: Equatable {
    let column: ResultColumn
    let ascending: Bool

    func precedes(_ left: SearchRow, _ right: SearchRow) -> Bool {
        let (a, b) = ascending ? (left, right) : (right, left)
        switch column {
        case .name:
            let x = a.name.lowercased().utf8, y = b.name.lowercased().utf8
            if !x.elementsEqual(y) { return x.lexicographicallyPrecedes(y) }
        case .path:
            break
        case .size:
            if a.size != b.size {
                guard let x = a.size else { return true }
                guard let y = b.size else { return false }
                return x < y
            }
        case .date:
            if a.modifiedSeconds != b.modifiedSeconds {
                return (a.modifiedSeconds ?? .min) < (b.modifiedSeconds ?? .min)
            }
            if a.modifiedNanos != b.modifiedNanos { return a.modifiedNanos < b.modifiedNanos }
        }
        return a.path.withUnsafeBytes { left in
            b.path.withUnsafeBytes { right in
                drill_compare_paths(left.bindMemory(to: UInt8.self).baseAddress, left.count,
                                    right.bindMemory(to: UInt8.self).baseAddress, right.count,
                                    column == .path) < 0
            }
        }
    }
}

// The Rust callback borrows its arguments only until it returns.
private final class HitBatch {
    var rows: [SearchRow] = []

    static let receive: DrillHitCallback = { context, bytes, count, name, rank, isDir, size, modified, nanos in
        guard let context, let bytes, let name,
              let url = CFURLCreateFromFileSystemRepresentation(nil, bytes, count, isDir) else {
            return
        }
        let batch = Unmanaged<HitBatch>.fromOpaque(context).takeUnretainedValue()
        // CFURL retains the original bytes, including non-UTF-8 names, through Launch Services.
        batch.rows.append(SearchRow(url: url as URL, path: Data(bytes: bytes, count: count),
                                    name: String(cString: name), rank: rank, isDirectory: isDir,
                                    size: size == .max ? nil : size,
                                    modifiedSeconds: modified == .min ? nil : modified, modifiedNanos: nanos))
    }
}

@MainActor
final class SearchModel: ObservableObject {
    enum Phase { case idle, searching, paused, stopped, finished, invalid }
    enum RowChange { case appended([SearchRow]), replaced }


    private static let searchInsidePhotosLibrariesKey = "searchInsidePhotosLibraries"
    private static let limitResultsKey = "limitSearchResults"
    private static let pageSizeKey = "searchResultPageSize"

    @Published var query: String {
        didSet {
            // Rust regexes distinguish composed and decomposed Unicode.
            if !oldValue.utf8.elementsEqual(query.utf8) { replaceSearch() }
        }
    }
    @Published var mode = SearchMode.files { didSet { if oldValue != mode { replaceSearch() } } }
    @Published var resultsView = ResultsViewMode.table
    @Published var selection: Data?
    var treeActionableSelection: Data?

    var canOpenSelection: Bool {
        guard let selection else { return false }
        return resultsView != .tree || treeActionableSelection == selection
    }
    // Publish the revision so the subject does not retain the old array during each append.
    private(set) var rows: [SearchRow] = [] { didSet { rowsRevision &+= 1 } }
    @Published private(set) var rowsRevision: UInt = 0
    // Only the active Tree consumes deltas. The other views read rows directly.
    var onRowsChanged: ((RowChange) -> Void)?
    private(set) var sort: ResultSort?
    @Published private(set) var phase = Phase.idle
    @Published private(set) var validationMessage: String?
    @Published private(set) var searchInsidePhotosLibraries: Bool
    @Published private(set) var limitResults: Bool
    @Published private(set) var pageSize: UInt32

    var isSearching: Bool { phase == .searching }
    var canContinue: Bool { phase == .paused }
    var canStop: Bool { isSearching || canContinue }

    var status: String {
        let count = "\(rows.count) \(rows.count == 1 ? "result" : "results")"
        switch phase {
        case .searching: return "Searching · \(count)"
        case .paused: return "\(count) · More results available"
        case .stopped: return "Stopped · \(count)"
        case .idle, .finished: return count
        case .invalid: return validationMessage ?? "Invalid query"
        }
    }

    private let root: URL?
    private let folderPriorityDemo: FolderPriorityDemo?
    var isFolderPriorityDemo: Bool { folderPriorityDemo != nil }
    private let defaults: UserDefaults
    private var additionalRoots: [Data] = []
    private let discoveryCache = drill_discovery_cache_create()
    private let openURL: (URL) -> Void
    private let pollBatchSize: UInt32
    private var pageStart = 0
    private var exactCount = 0
    private var prefixCount = 0
    private var lookahead: SearchRow?
    private var handle: OpaquePointer?
    private var polling: Task<Void, Never>?
    private var hintRequest: Task<Void, Never>?
    private var folderHints = Data()

    init(root: URL? = nil, defaults: UserDefaults = .standard, pollBatchSize: UInt32 = 64, pageSize: UInt32 = 10_000,
         folderPriorityDemo: FolderPriorityDemo? = nil,
         openURL: @escaping (URL) -> Void = { url in
             NSWorkspace.shared.open(url, configuration: NSWorkspace.OpenConfiguration()) { _, error in
                 if let error { DispatchQueue.main.async { NSApp.presentError(error) } }
             }
         }) {
        self.root = root
        self.folderPriorityDemo = root == nil ? nil : folderPriorityDemo
        _query = Published(wrappedValue: root != nil && folderPriorityDemo != nil ? "electricity statement" : "")
        self.defaults = defaults
        searchInsidePhotosLibraries = Self.savedBoolean(forKey: Self.searchInsidePhotosLibrariesKey, in: defaults) ?? false
        limitResults = Self.savedBoolean(forKey: Self.limitResultsKey, in: defaults) ?? true
        if let number = defaults.object(forKey: Self.pageSizeKey) as? NSNumber,
           CFGetTypeID(number) != CFBooleanGetTypeID(),
           let savedSize = UInt32(exactly: number.doubleValue), savedSize > 0 {
            self.pageSize = savedSize
        } else {
            self.pageSize = max(1, pageSize)
        }
        self.openURL = openURL
        self.pollBatchSize = min(max(1, pollBatchSize), 256)
    }

    private static func savedBoolean(forKey key: String, in defaults: UserDefaults) -> Bool? {
        guard let number = defaults.object(forKey: key) as? NSNumber,
              CFGetTypeID(number) == CFBooleanGetTypeID() else { return nil }
        return number.boolValue
    }

    deinit {
        hintRequest?.cancel()
        polling?.cancel()
        drill_search_free(handle)
        drill_discovery_cache_free(discoveryCache)
    }

    func open(row: SearchRow) { openURL(row.url) }

    func openSelection() {
        guard canOpenSelection, let selection, let row = rows.first(where: { $0.path == selection }) else { return }
        open(row: row)
    }

    func moveSelection(by offset: Int) {
        guard !rows.isEmpty else { return }
        let current = selection.flatMap { path in rows.firstIndex { $0.path == path } } ?? -1
        let target = max(-1, min(rows.count - 1, current + offset))
        selection = target < 0 ? nil : rows[target].id
    }

    func stop() {
        guard canStop else { return }
        discardHandle()
        phase = .stopped
    }

    func setSearchInsidePhotosLibraries(_ enabled: Bool) {
        guard enabled != searchInsidePhotosLibraries else { return }
        searchInsidePhotosLibraries = enabled
        defaults.set(enabled, forKey: Self.searchInsidePhotosLibrariesKey)
        drill_discovery_cache_reset(discoveryCache)
        switch phase {
        case .searching, .paused, .finished: replaceSearch(debounce: false)
        case .idle, .stopped, .invalid: break
        }
    }

    func setLimitResults(_ enabled: Bool) {
        guard enabled != limitResults else { return }
        limitResults = enabled
        defaults.set(enabled, forKey: Self.limitResultsKey)
        resumeIfPageHasRoom()
    }

    func setPageSize(_ size: UInt32) {
        guard size > 0, size != pageSize else { return }
        pageSize = size
        defaults.set(Int(size), forKey: Self.pageSizeKey)
        resumeIfPageHasRoom()
    }

    private var pageRemaining: Int {
        guard limitResults else { return Int.max }
        let size = Int(pageSize)
        let boundary = min(pageStart, Int.max - size) + size
        // A smaller page can stop streaming, but it never retracts rows.
        return max(rows.count, boundary) - rows.count
    }

    func resume() {
        guard canContinue else { return }
        pageStart = rows.count
        resumeIfPageHasRoom()
    }

    private func resumeIfPageHasRoom() {
        guard canContinue, pageRemaining > 0 else { return }
        guard let handle, let lookahead else { return }
        self.lookahead = nil
        append([lookahead])
        drill_search_set_paused(handle, false)
        phase = .searching
        schedulePolls(starting: false)
    }

    func startBrowsingOnLaunch() {
        guard phase == .idle else { return }
        replaceSearch(debounce: isFolderPriorityDemo)
    }

    private func replaceSearch(debounce: Bool = true) {
        discardHandle()
        selection = nil
        rows.removeAll()
        onRowsChanged?(.replaced)
        exactCount = 0
        prefixCount = 0
        pageStart = 0
        validationMessage = nil
        guard !query.utf8.contains(0) else {
            validationMessage = "A search query cannot contain a NUL character."
            phase = .invalid
            return
        }
        phase = .searching
        if debounce, let folderPriorityDemo, mode == .files, FolderPriorityDemo.acceptsQuery(for: query) {
            let query = self.query
            // Give the relay the existing debounce window. The scan starts on
            // time even if the request has failed or is still in flight.
            hintRequest = Task { @MainActor [weak self] in
                guard !Task.isCancelled,
                      let paths = try? await folderPriorityDemo.requestHints(query),
                      !Task.isCancelled else { return }
                self?.folderHints = FolderPriorityDemo.encodeHints(paths)
            }
        }
        // The bridge starts workers without waiting for query parsing or filesystem I/O.
        if !debounce { start() }
        schedulePolls(starting: debounce)
    }

    private func discardHandle() {
        polling?.cancel()
        polling = nil
        drill_search_free(handle)
        handle = nil
        lookahead = nil
        hintRequest?.cancel()
        hintRequest = nil
        folderHints = Data()
    }

    // Rust limits each poll to one small batch. Give the main actor a turn for
    // input and painting while results are queued, and back off when it is idle.
    var waitAfterPoll: @MainActor (_ filledBatch: Bool) async throws -> Void = { filledBatch in
        if filledBatch {
            await Task.yield()
        } else {
            try await Task.sleep(nanoseconds: 30_000_000)
        }
    }

    private func schedulePolls(starting: Bool) {
        polling?.cancel()
        polling = Task { @MainActor [weak self] in
            if starting {
                do { try await Task.sleep(nanoseconds: 250_000_000) } catch { return }
                guard !Task.isCancelled else { return }
                self?.start()
            }
            while !Task.isCancelled && self?.isSearching == true {
                let filledBatch = self?.poll() ?? false
                guard self?.isSearching == true, let wait = self?.waitAfterPoll else { return }
                do { try await wait(filledBatch) } catch { return }
            }
        }
    }

    func addSearchRoot(_ url: URL) {
        guard url.isFileURL, let path = url.withUnsafeFileSystemRepresentation({ pointer in
            pointer.map { Data(bytes: $0, count: strlen($0) + 1) }
        }) else { return }
        if !additionalRoots.contains(path) { additionalRoots.append(path) }
        // Selecting a previously added folder can grant access it lacked on
        // the last scan. Keep the user's explicit Stop until their next query.
        drill_discovery_cache_reset(discoveryCache)
        if phase != .stopped { replaceSearch() }
    }

    private func start() {
        let requestedHints = hintRequest != nil
        hintRequest?.cancel()
        hintRequest = nil
        let hints = folderHints
        folderHints = Data()
        let apps = mode == .apps
        let cache = apps ? nil : discoveryCache
        let searchInsidePhotosLibraries = self.searchInsidePhotosLibraries
        let additional = additionalRoots.reduce(into: Data()) { $0.append($1) }
        handle = additional.withUnsafeBytes { buffer in
            let paths = buffer.bindMemory(to: UInt8.self)
            return query.withCString { text in
                func begin(_ base: UnsafePointer<UInt8>?, _ count: Int) -> OpaquePointer? {
                    guard !hints.isEmpty else {
                        return drill_search_start_with_options(text, apps, base, count, paths.baseAddress,
                                                               paths.count, cache, searchInsidePhotosLibraries)
                    }
                    return hints.withUnsafeBytes { buffer in
                        let priority = buffer.bindMemory(to: UInt8.self)
                        return drill_search_start_with_folder_hints(text, apps, base, count, paths.baseAddress,
                                                                   paths.count, cache, searchInsidePhotosLibraries,
                                                                   priority.baseAddress, priority.count)
                    }
                }
                guard let root else { return begin(nil, 0) }
                return root.withUnsafeFileSystemRepresentation { path in
                    guard let path else { return nil }
                    let base = UnsafeRawPointer(path).assumingMemoryBound(to: UInt8.self)
                    return begin(base, strlen(path))
                }
            }
        }
        if handle == nil {
            validationMessage = "Could not start the search."
            phase = .invalid
        } else if requestedHints {
            let count = hints.reduce(into: 0) { count, byte in
                if byte == 0 { count += 1 }
            }
            FileHandle.standardError.write(Data("Folder Priority Demo sent \(count) folder hints to Drill.\n".utf8))
        }
    }

    private func poll() -> Bool {
        guard let handle else { return false }
        let batch = HitBatch()
        let remaining = pageRemaining
        // One extra hit distinguishes a paused scan from an exact final page.
        let maxHits = min(Int(pollBatchSize) - 1, remaining) + 1
        let done = drill_search_poll(handle, UInt32(maxHits),
                                     Unmanaged.passUnretained(batch).toOpaque(), HitBatch.receive)
        if let error = drill_search_error(handle) {
            validationMessage = String(cString: error)
            discardHandle()
            phase = .invalid
            return false
        }
        let filledBatch = batch.rows.count == maxHits
        if batch.rows.count > remaining {
            lookahead = batch.rows.removeLast()
            drill_search_set_paused(handle, true)
            phase = .paused
        }
        append(batch.rows)
        if done != 0 && lookahead == nil {
            discardHandle()
            phase = .finished
        }
        return filledBatch
    }

    func setSort(_ order: ResultSort) {
        guard sort != order else { return }
        sort = order
        rows.sort(by: order.precedes)
        onRowsChanged?(.replaced)
    }

    func append(_ batch: [SearchRow]) {
        guard !batch.isEmpty else { return }
        if let sort {
            // Merge the little incoming run into the already sorted visible results.
            let incoming = batch.sorted(by: sort.precedes)
            var merged: [SearchRow] = []
            merged.reserveCapacity(rows.count + incoming.count)
            var start = 0
            for row in incoming {
                var low = start
                var high = rows.count
                while low < high {
                    let middle = low + (high - low) / 2
                    if sort.precedes(rows[middle], row) { low = middle + 1 }
                    else { high = middle }
                }
                merged.append(contentsOf: rows[start..<low])
                merged.append(row)
                start = low
            }
            merged.append(contentsOf: rows[start...])
            rows = merged
        } else {
            let exact = batch.filter { $0.rank == 0 }
            if !exact.isEmpty {
                rows.insert(contentsOf: exact, at: exactCount)
                exactCount += exact.count
            }
            let prefix = batch.filter { $0.rank == 1 }
            if !prefix.isEmpty {
                rows.insert(contentsOf: prefix, at: exactCount + prefixCount)
                prefixCount += prefix.count
            }
            let partial = batch.filter { $0.rank >= 2 }
            if !partial.isEmpty {
                rows.append(contentsOf: partial)
            }
        }
        onRowsChanged?(.appended(batch))
    }
}
