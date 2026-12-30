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
