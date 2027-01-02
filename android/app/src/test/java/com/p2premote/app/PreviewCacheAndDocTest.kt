package com.p2premote.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.io.File
import java.nio.file.Files
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

class PreviewCacheAndDocTest {

    private fun buildZipBytes(entries: Map<String, String>): ByteArray {
        val out = ByteArrayOutputStream()
        ZipOutputStream(out).use { zos ->
            for ((name, content) in entries) {
                zos.putNextEntry(ZipEntry(name))
                zos.write(content.toByteArray(Charsets.UTF_8))
                zos.closeEntry()
            }
        }
        return out.toByteArray()
    }

    private fun createTempFileWithSizeAndMtime(
        dir: File,
        name: String,
        sizeBytes: Int,
        mtimeMs: Long,
    ): File {
        val file = File(dir, name)
        file.writeBytes(ByteArray(sizeBytes) { 0x41 })
        assertTrue(file.setLastModified(mtimeMs))
        return file
    }

    @Test
    fun sweepPreviewDirectoryDeletesExpiredAndTempFilesAndPreservesKeepPaths() {
        val dir = Files.createTempDirectory("p2p-preview-sweep-test").toFile()
        try {
            val nowMs = 1_700_000_000_000L
            val maxAgeMs = 30L * 60_000L

            val expired = createTempFileWithSizeAndMtime(dir, "old.pdf", 512, nowMs - 40L * 60_000L)
            val keptExpired = createTempFileWithSizeAndMtime(dir, "active.pdf", 512, nowMs - 45L * 60_000L)
            val stalePart = createTempFileWithSizeAndMtime(dir, "download.pdf.part", 256, nowMs - 3L * 60_000L)
            val staleTmp = createTempFileWithSizeAndMtime(dir, "txt_123.tmp", 128, nowMs - 5L * 60_000L)
            val freshPart = createTempFileWithSizeAndMtime(dir, "active.docx.part", 128, nowMs - 30_000L)
            val freshFile = createTempFileWithSizeAndMtime(dir, "recent.pdf", 512, nowMs - 5L * 60_000L)

            val deleted = PreviewCacheManager.sweepPreviewDirectory(
                dir = dir,
                nowMs = nowMs,
                maxAgeMs = maxAgeMs,
                maxTotalBytes = 10L * 1024L * 1024L,
                keepPaths = setOf(keptExpired.absolutePath),
            )

            assertEquals(3, deleted)
            assertFalse("Expired file should be deleted", expired.exists())
            assertFalse("Stale .part file >2m should be deleted", stalePart.exists())
            assertFalse("Stale .tmp file >2m should be deleted", staleTmp.exists())
            assertTrue("Kept active file must survive even if expired", keptExpired.exists())
            assertTrue("Fresh .part file <2m should survive when maxAgeMs > 0", freshPart.exists())
            assertTrue("Recent file should survive", freshFile.exists())

            // When maxAgeMs == 0L, even fresh .part/.tmp must be cleaned immediately (except keepPaths)
            val deletedZeroAge = PreviewCacheManager.sweepPreviewDirectory(
                dir = dir,
                nowMs = nowMs,
                maxAgeMs = 0L,
                maxTotalBytes = 10L * 1024L * 1024L,
                keepPaths = setOf(keptExpired.absolutePath),
            )
            assertEquals(2, deletedZeroAge)
            assertFalse("Fresh .part file should be deleted when maxAgeMs == 0", freshPart.exists())
            assertFalse("Recent file older than 0ms should be deleted", freshFile.exists())
            assertTrue("Kept active file must still survive", keptExpired.exists())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun sweepPreviewDirectoryEvictsOldestFirstToEnforceMaxTotalBytes() {
        val dir = Files.createTempDirectory("p2p-preview-budget-test").toFile()
        try {
            val nowMs = 1_700_000_000_000L
            val f1Oldest = createTempFileWithSizeAndMtime(dir, "f1.bin", 1000, nowMs - 10_000L)
            val f2Middle = createTempFileWithSizeAndMtime(dir, "f2.bin", 1000, nowMs - 5_000L)
            val f3Newest = createTempFileWithSizeAndMtime(dir, "f3.bin", 1000, nowMs - 1_000L)
            val f4KeptOld = createTempFileWithSizeAndMtime(dir, "f4_kept.bin", 600, nowMs - 20_000L)

            val deleted = PreviewCacheManager.sweepPreviewDirectory(
                dir = dir,
                nowMs = nowMs,
                maxAgeMs = 30L * 60_000L,
                maxTotalBytes = 1800L,
                keepPaths = setOf(f4KeptOld.canonicalPath),
            )

            // Total was 3600 -> evict f1 (2600) -> evict f2 (1600 <= 1800); f4KeptOld + f3Newest remain
            assertEquals(2, deleted)
            assertFalse("Oldest evictable file should be removed", f1Oldest.exists())
            assertFalse("Second oldest evictable file should be removed", f2Middle.exists())
            assertTrue("Newest file within budget should remain", f3Newest.exists())
            assertTrue("Kept file must remain regardless of age", f4KeptOld.exists())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun deleteFileQuietlyRemovesTargetAndSiblingPartFile() {
        val dir = Files.createTempDirectory("p2p-preview-delete-test").toFile()
        try {
            val target = File(dir, "doc.pdf").apply { writeText("pdf") }
            val siblingPart = File(dir, "doc.pdf.part").apply { writeText("partial") }
            val unrelated = File(dir, "other.pdf").apply { writeText("keep") }

            PreviewCacheManager.deleteFileQuietly(target)
            assertFalse(target.exists())
            assertFalse(siblingPart.exists())
            assertTrue(unrelated.exists())

            // Null-safe and idempotent
            PreviewCacheManager.deleteFileQuietly(null)
            PreviewCacheManager.deleteFileQuietly(target)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun parseDocxBlocksParsesInMemoryZipWithoutTouchingDisk() {
        val documentXml = """
            <?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>
                <w:p>
                  <w:r><w:t>Hello</w:t><w:tab/><w:t>World</w:t></w:r>
                </w:p>
                <w:p>
                  <w:r><w:t>Line 1</w:t><w:br/><w:t>Line 2</w:t></w:r>
                </w:p>
                <w:tbl>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Name</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Score</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Alice</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>98</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
              </w:body>
            </w:document>
        """.trimIndent()

        val docxBytes = buildZipBytes(mapOf("word/document.xml" to documentXml))
        val blocks = parseDocxBlocks(docxBytes)

        assertEquals(3, blocks.size)
        assertEquals(DocxBlock.Paragraph("Hello\tWorld"), blocks[0])
        assertEquals(DocxBlock.Paragraph("Line 1\nLine 2"), blocks[1])
        assertEquals(
            DocxBlock.Table(
                listOf(
                    listOf("Name", "Score"),
                    listOf("Alice", "98"),
                )
            ),
            blocks[2],
        )
    }

    @Test
    fun parseXlsxWorkbookParsesInMemoryZipWithoutTouchingDisk() {
        val workbookXml = """
            <?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
                      xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
              <sheets>
                <sheet name="Summary" sheetId="1" r:id="rId1"/>
                <sheet name="Notes" sheetId="2" r:id="rId2"/>
              </sheets>
            </workbook>
        """.trimIndent()

        val relsXml = """
            <?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
              <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
              <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
            </Relationships>
        """.trimIndent()

        val sharedStringsXml = """
            <?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="2" uniqueCount="2">
              <si><t>Item</t></si>
              <si><t>Widget</t></si>
            </sst>
        """.trimIndent()

        val sheet1Xml = """
            <?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
              <sheetData>
                <row r="1">
                  <c r="A1" t="s"><v>0</v></c>
                  <c r="B1" t="inlineStr"><is><t>Qty</t></is></c>
                  <c r="C1" t="inlineStr"><is><t>Active</t></is></c>
                </row>
                <row r="2">
                  <c r="A2" t="s"><v>1</v></c>
                  <c r="B2"><v>42</v></c>
                  <c r="C2" t="b"><v>1</v></c>
                </row>
              </sheetData>
            </worksheet>
        """.trimIndent()

        val sheet2Xml = """
            <?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
              <sheetData>
                <row r="1">
                  <c r="A1" t="inlineStr"><is><t>In-memory OK</t></is></c>
                </row>
              </sheetData>
            </worksheet>
        """.trimIndent()

        val xlsxBytes = buildZipBytes(
            mapOf(
                "xl/workbook.xml" to workbookXml,
                "xl/_rels/workbook.xml.rels" to relsXml,
                "xl/sharedStrings.xml" to sharedStringsXml,
                "xl/worksheets/sheet1.xml" to sheet1Xml,
                "xl/worksheets/sheet2.xml" to sheet2Xml,
            )
        )

        val sheets = parseXlsxWorkbook(xlsxBytes)
        assertEquals(2, sheets.size)

        val summary = sheets[0]
        assertEquals("Summary", summary.name)
        assertEquals(3, summary.maxColumns)
        assertFalse(summary.truncated)
        assertEquals(
            listOf(
                listOf("Item", "Qty", "Active"),
                listOf("Widget", "42", "TRUE"),
            ),
            summary.rows,
        )

        val notes = sheets[1]
        assertEquals("Notes", notes.name)
        assertEquals(listOf(listOf("In-memory OK")), notes.rows)
    }

    @Test
    fun thumbnailNegativeCacheTracksTtlAndHostClearing() {
        ThumbnailMemoryCache.clearAll()
        val keyA = "host-a|/photos/a.heic|1024|100"
        val keyB = "host-b|/photos/b.heic|2048|200"
        val t0 = 1_700_000_000_000L

        assertFalse(ThumbnailMemoryCache.isNegativelyCached(keyA, t0))
        ThumbnailMemoryCache.markNegative(keyA, t0)
        ThumbnailMemoryCache.markNegative(keyB, t0)

        assertTrue(ThumbnailMemoryCache.isNegativelyCached(keyA, t0 + 59_000L))
        assertFalse(ThumbnailMemoryCache.isNegativelyCached(keyA, t0 + 60_000L))

        ThumbnailMemoryCache.markNegative(keyA, t0)
        ThumbnailMemoryCache.clearForHost("host-a")
        assertFalse(ThumbnailMemoryCache.isNegativelyCached(keyA, t0 + 1_000L))
        assertTrue(ThumbnailMemoryCache.isNegativelyCached(keyB, t0 + 1_000L))

        ThumbnailMemoryCache.clearAll()
        assertFalse(ThumbnailMemoryCache.isNegativelyCached(keyB, t0 + 1_000L))
    }
}
