package com.p2premote.app

import java.util.Locale

enum class FileSortField(val label: String) {
    NAME("名称"),
    MODIFIED("修改时间"),
    SIZE("大小"),
    TYPE("类型")
}

enum class FileTypeFilter(val label: String) {
    ALL("全部"),
    DIR("文件夹"),
    VIDEO("视频"),
    AUDIO("音频"),
    IMAGE("图片"),
    DOC("文档"),
    OTHER("其他")
}

private val EXTRA_DOC_EXTENSIONS = setOf(
    "doc", "ppt", "pptx", "xls", "rtf", "epub", "odt", "ods", "odp", "pages", "numbers", "key"
)

internal fun classifyFileFilterCategory(entry: FileEntry): FileTypeFilter {
    if (entry.isDir) return FileTypeFilter.DIR
    val kind = classifyMediaAndDocPreviewKind(entry.name)
    return when (kind) {
        "video" -> FileTypeFilter.VIDEO
        "audio" -> FileTypeFilter.AUDIO
        "image" -> FileTypeFilter.IMAGE
        "pdf", "docx", "xlsx", "text" -> FileTypeFilter.DOC
        else -> {
            val ext = entry.name.trim().lowercase(Locale.US).substringAfterLast('.', "")
            if (ext in EXTRA_DOC_EXTENSIONS) FileTypeFilter.DOC else FileTypeFilter.OTHER
        }
    }
}

internal fun filterAndSortFileEntries(
    entries: List<FileEntry>,
    typeFilter: FileTypeFilter = FileTypeFilter.ALL,
    query: String = "",
    sortField: FileSortField = FileSortField.NAME,
    ascending: Boolean = true
): List<FileEntry> {
    val cleanQuery = query.trim().lowercase(Locale.US)
    val filtered = entries.filter { entry ->
        val matchesType = typeFilter == FileTypeFilter.ALL || classifyFileFilterCategory(entry) == typeFilter
        val matchesQuery = cleanQuery.isEmpty() || entry.name.lowercase(Locale.US).contains(cleanQuery)
        matchesType && matchesQuery
    }

    val valueComparator = Comparator<FileEntry> { a, b ->
        // Always keep folders grouped before files
        if (a.isDir != b.isDir) {
            return@Comparator if (a.isDir) -1 else 1
        }
        val primary = when (sortField) {
            FileSortField.NAME -> a.name.lowercase(Locale.US).compareTo(b.name.lowercase(Locale.US))
            FileSortField.MODIFIED -> a.modifiedUnix.compareTo(b.modifiedUnix)
            FileSortField.SIZE -> a.size.compareTo(b.size)
            FileSortField.TYPE -> {
                val extA = if (a.isDir) "" else a.name.substringAfterLast('.', "").lowercase(Locale.US)
                val extB = if (b.isDir) "" else b.name.substringAfterLast('.', "").lowercase(Locale.US)
                extA.compareTo(extB)
            }
        }
        val directed = if (ascending) primary else -primary
        if (directed != 0) directed else a.name.lowercase(Locale.US).compareTo(b.name.lowercase(Locale.US))
    }

    return filtered.sortedWith(valueComparator)
}

/**
 * Normalizes a remote folder path for equality comparison by trimming whitespace
 * and trailing `/` or `\` separators (while preserving root `"/"` as `"/"`).
 */
internal fun normalizePathForComparison(path: String?): String {
    if (path == null) return ""
    val trimmed = path.trim()
    if (trimmed.isEmpty()) return ""
    val stripped = trimmed.trimEnd('/', '\\')
    return if (stripped.isEmpty()) "/" else stripped
}

data class HostShortcutPrefs(
    val hiddenPaths: Set<String> = emptySet(),
    val labelOverrides: Map<String, String> = emptyMap(),
    val orderedPaths: List<String> = emptyList(),
)

/**
 * Normalizes a remote shortcut/folder path into a stable cross-channel key:
 * - Preserves Unix root `"/"` (never collapses it to `""`)
 * - Normalizes Windows slashes (`/` -> `\`), drive-letter case (`C:` / `c:/` -> `c:\`),
 *   and lowercase comparison for Windows paths
 * - Strips trailing slashes (except `"/"` and `"X:\"`) and trims whitespace.
 */
private val MULTI_BACKSLASH_REGEX = Regex("\\\\+")
private val MULTI_SLASH_REGEX = Regex("/+")

internal fun normalizeShortcutPathKey(path: String): String {
    val trimmed = path.trim()
    if (trimmed.isEmpty()) return ""
    val isDrivePath = trimmed.length >= 2 && trimmed[0].isLetter() && trimmed[1] == ':'
    val isUncPath = trimmed.startsWith("\\\\")
    val isWindowsStyle = isDrivePath || isUncPath || (!trimmed.startsWith("/") && trimmed.contains('\\'))
    if (isWindowsStyle) {
        val unified = trimmed.replace('/', '\\')
        val collapsed = if (isUncPath) {
            "\\\\" + MULTI_BACKSLASH_REGEX.replace(unified.drop(2)) { "\\" }
        } else {
            MULTI_BACKSLASH_REGEX.replace(unified) { "\\" }
        }
        val stripped = collapsed.trimEnd('\\')
        if (stripped.isEmpty()) {
            return if (isUncPath) "\\\\" else "\\"
        }
        return if (stripped.length == 2 && stripped[0].isLetter() && stripped[1] == ':') {
            "${stripped}\\".lowercase(Locale.US)
        } else {
            stripped.lowercase(Locale.US)
        }
    }
    val collapsed = MULTI_SLASH_REGEX.replace(trimmed) { "/" }
    val stripped = collapsed.trimEnd('/')
    return if (stripped.isEmpty()) "/" else stripped
}

/**
 * Pushes [fromPath] onto the navigation origin stack when transitioning to a distinct [toPath].
 * `null` represents File Manager Home. Duplicate/same-path transitions are ignored,
 * and stack depth is capped at [maxDepth].
 */
internal fun pushNavigationOrigin(
    stack: List<String?>,
    fromPath: String?,
    toPath: String?,
    maxDepth: Int = 64
): List<String?> {
    if (maxDepth <= 0) return emptyList()
    val isSameLocation = when {
        fromPath == null && toPath == null -> true
        fromPath == null || toPath == null -> false
        else -> normalizeShortcutPathKey(fromPath) == normalizeShortcutPathKey(toPath)
    }
    if (isSameLocation) return stack
    val updated = stack + fromPath
    return if (updated.size > maxDepth) updated.takeLast(maxDepth) else updated
}

/**
 * Pops the most recent navigation origin from [stack], returning `Pair(topEntry, remainingStack)`
 * or `null` when [stack] is empty.
 */
internal fun popNavigationOrigin(stack: List<String?>): Pair<String?, List<String?>>? {
    if (stack.isEmpty()) return null
    return stack.last() to stack.dropLast(1)
}

/**
 * Resolves the visible common shortcuts for a device by filtering hidden paths,
 * applying per-path label overrides (keyed by normalized path so Direct Chinese and
 * Proxy English labels map to the same entry), and sorting by custom order while
 * keeping newly discovered entries at the end in discovery order.
 */
internal fun resolveVisibleShortcuts(
    discovered: List<ShortcutEntry>,
    prefs: HostShortcutPrefs
): List<ShortcutEntry> {
    val hidden = prefs.hiddenPaths
        .map { normalizeShortcutPathKey(it) }
        .filter { it.isNotEmpty() }
        .toSet()
    val labels = LinkedHashMap<String, String>(prefs.labelOverrides.size)
    prefs.labelOverrides.forEach { (rawPath, rawLabel) ->
        val key = normalizeShortcutPathKey(rawPath)
        val cleanLabel = rawLabel.trim()
        if (key.isNotEmpty() && cleanLabel.isNotEmpty()) {
            labels[key] = cleanLabel
        }
    }
    val orderIndex = LinkedHashMap<String, Int>(prefs.orderedPaths.size)
    prefs.orderedPaths.forEach { rawPath ->
        val key = normalizeShortcutPathKey(rawPath)
        if (key.isNotEmpty() && key !in orderIndex) {
            orderIndex[key] = orderIndex.size
        }
    }

    val indexed = discovered.mapIndexedNotNull { idx, entry ->
        val key = normalizeShortcutPathKey(entry.path)
        if (key.isNotEmpty() && key in hidden) {
            null
        } else {
            val overridden = labels[key]
            val resolved = if (overridden != null) entry.copy(label = overridden) else entry
            Triple(resolved, orderIndex[key], idx)
        }
    }

    return indexed
        .sortedWith(
            compareBy<Triple<ShortcutEntry, Int?, Int>> { it.second == null }
                .thenBy { it.second ?: Int.MAX_VALUE }
                .thenBy { it.third }
        )
        .map { it.first }
}

/**
 * Returns auto-discovered shortcut entries that are currently hidden by [prefs].
 */
internal fun resolveHiddenShortcuts(
    discovered: List<ShortcutEntry>,
    prefs: HostShortcutPrefs
): List<ShortcutEntry> {
    val hidden = prefs.hiddenPaths
        .map { normalizeShortcutPathKey(it) }
        .filter { it.isNotEmpty() }
        .toSet()
    if (hidden.isEmpty()) return emptyList()
    val labels = LinkedHashMap<String, String>(prefs.labelOverrides.size)
    prefs.labelOverrides.forEach { (rawPath, rawLabel) ->
        val key = normalizeShortcutPathKey(rawPath)
        val cleanLabel = rawLabel.trim()
        if (key.isNotEmpty() && cleanLabel.isNotEmpty()) {
            labels[key] = cleanLabel
        }
    }
    return discovered.mapNotNull { entry ->
        val key = normalizeShortcutPathKey(entry.path)
        if (key.isNotEmpty() && key in hidden) {
            val overridden = labels[key]
            if (overridden != null) entry.copy(label = overridden) else entry
        } else {
            null
        }
    }
}

/**
 * Moves an item within [visible] from [fromIndex] to [toIndex] and returns the updated
 * normalized `orderedPaths` list.
 */
internal fun moveShortcutOrder(
    visible: List<ShortcutEntry>,
    fromIndex: Int,
    toIndex: Int
): List<String> {
    if (fromIndex !in visible.indices || toIndex !in visible.indices || fromIndex == toIndex) {
        return visible.map { normalizeShortcutPathKey(it.path) }.filter { it.isNotEmpty() }
    }
    val mutable = visible.toMutableList()
    val moved = mutable.removeAt(fromIndex)
    mutable.add(toIndex, moved)
    return mutable.map { normalizeShortcutPathKey(it.path) }.filter { it.isNotEmpty() }
}

/**
 * Infers an accurate MIME type from a filename extension for MediaStore saves,
 * system `ACTION_VIEW` intents, and `ACTION_SEND` sharing.
 */
internal fun inferMimeTypeFromFileName(name: String): String {
    val clean = name.trim()
    val dotIdx = clean.lastIndexOf('.')
    val ext = if (dotIdx > 0 && dotIdx < clean.lastIndex) {
        clean.substring(dotIdx + 1).lowercase(Locale.US)
    } else {
        ""
    }
    return when (ext) {
        // Images
        "jpg", "jpeg" -> "image/jpeg"
        "png" -> "image/png"
        "webp" -> "image/webp"
        "gif" -> "image/gif"
        "bmp" -> "image/bmp"
        "heic" -> "image/heic"
        "heif" -> "image/heif"
        "svg" -> "image/svg+xml"
        "ico" -> "image/x-icon"
        "tif", "tiff" -> "image/tiff"
        // Videos
        "mp4", "m4v" -> "video/mp4"
        "mkv" -> "video/x-matroska"
        "webm" -> "video/webm"
        "mov" -> "video/quicktime"
        "avi" -> "video/x-msvideo"
        "ts", "m2ts", "mts" -> "video/mp2t"
        "flv", "f4v" -> "video/x-flv"
        "3gp" -> "video/3gpp"
        "3g2" -> "video/3gpp2"
        "wmv" -> "video/x-ms-wmv"
        "mpg", "mpeg", "vob" -> "video/mpeg"
        "ogv" -> "video/ogg"
        // Audio
        "mp3" -> "audio/mpeg"
        "wav" -> "audio/wav"
        "flac" -> "audio/flac"
        "m4a" -> "audio/mp4"
        "aac" -> "audio/aac"
        "ogg", "opus" -> "audio/ogg"
        "wma" -> "audio/x-ms-wma"
        "amr" -> "audio/amr"
        "aif", "aiff" -> "audio/aiff"
        // Documents & Office
        "pdf" -> "application/pdf"
        "docx" -> "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        "doc" -> "application/msword"
        "xlsx" -> "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        "xls" -> "application/vnd.ms-excel"
        "pptx" -> "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        "ppt" -> "application/vnd.ms-powerpoint"
        "rtf" -> "application/rtf"
        "epub" -> "application/epub+zip"
        // Text & Data
        "txt", "log", "md", "markdown", "ini", "cfg", "conf", "yaml", "yml", "toml" -> "text/plain"
        "csv" -> "text/csv"
        "json" -> "application/json"
        "xml" -> "application/xml"
        "html", "htm" -> "text/html"
        // Archives & Packages
        "zip" -> "application/zip"
        "rar" -> "application/vnd.rar"
        "7z" -> "application/x-7z-compressed"
        "gz", "tgz" -> "application/gzip"
        "tar" -> "application/x-tar"
        "apk" -> "application/vnd.android.package-archive"
        else -> "application/octet-stream"
    }
}

/**
 * Resolves a non-colliding filename against [existingNames] (case-insensitive to stay safe on
 * both Windows and Unix hosts). If [fileName] does not collide, returns it unchanged; otherwise
 * inserts `" (1)"`, `" (2)"`, etc. before the file extension.
 */
internal fun resolveUniqueFileName(existingNames: Set<String>, fileName: String): String {
    val clean = fileName.trim()
    if (clean.isEmpty()) return clean
    val lowerExisting = existingNames
        .asSequence()
        .map { it.trim().lowercase(Locale.US) }
        .filter { it.isNotEmpty() }
        .toHashSet()
    if (clean.lowercase(Locale.US) !in lowerExisting) {
        return clean
    }
    val dotIdx = clean.lastIndexOf('.')
    val hasExtension = dotIdx > 0 && dotIdx < clean.lastIndex
    val base = if (hasExtension) clean.substring(0, dotIdx) else clean
    val ext = if (hasExtension) clean.substring(dotIdx) else ""
    var counter = 1
    while (true) {
        val candidate = "$base ($counter)$ext"
        if (candidate.lowercase(Locale.US) !in lowerExisting) {
            return candidate
        }
        counter += 1
    }
}

internal const val VIDEO_RESUME_MIN_MS = 5_000L
internal const val VIDEO_RESUME_END_MARGIN_MS = 10_000L
internal const val VIDEO_RESUME_MAX_ENTRIES = 50

internal fun buildVideoResumeKey(
    hostId: String,
    entryPath: String,
    size: Long,
    modifiedUnix: Long
): String = "$hostId|$entryPath|$size|$modifiedUnix"

internal fun shouldResumeVideoPosition(savedPosMs: Long, durationMs: Long): Boolean {
    if (savedPosMs <= VIDEO_RESUME_MIN_MS) return false
    if (durationMs <= VIDEO_RESUME_MIN_MS + VIDEO_RESUME_END_MARGIN_MS) return false
    return savedPosMs < durationMs - VIDEO_RESUME_END_MARGIN_MS
}

internal fun shouldClearVideoResumePosition(currentPosMs: Long, durationMs: Long): Boolean {
    if (durationMs <= 0L) return false
    return currentPosMs >= (durationMs - VIDEO_RESUME_END_MARGIN_MS).coerceAtLeast(0L)
}

internal fun pruneVideoResumeEntries(
    entries: Map<String, Pair<Long, Long>>,
    maxEntries: Int = VIDEO_RESUME_MAX_ENTRIES
): LinkedHashMap<String, Pair<Long, Long>> {
    val limit = maxEntries.coerceAtLeast(0)
    val result = LinkedHashMap<String, Pair<Long, Long>>()
    if (limit == 0) return result
    entries.entries
        .sortedByDescending { it.value.second }
        .take(limit)
        .forEach { (k, v) -> result[k] = v }
    return result
}
