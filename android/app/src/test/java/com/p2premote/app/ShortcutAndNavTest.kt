package com.p2premote.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ShortcutAndNavTest {

    @Test
    fun pushAndPopNavigationOrigin_shortcutFromHomeReturnsHomeInOneBack() {
        val afterJump = pushNavigationOrigin(
            stack = emptyList(),
            fromPath = null,
            toPath = "C:\\Users\\Alice\\Downloads"
        )
        assertEquals(listOf<String?>(null), afterJump)

        val popped = popNavigationOrigin(afterJump)
        assertNotNull(popped)
        assertNull(popped!!.first)
        assertTrue(popped.second.isEmpty())
    }

    @Test
    fun pushAndPopNavigationOrigin_nestedJumpUnwindsInReverseOrder() {
        val downloads = "C:\\Users\\Alice\\Downloads"
        val work = "C:\\Users\\Alice\\Downloads\\Work"

        val s1 = pushNavigationOrigin(emptyList(), fromPath = null, toPath = downloads)
        val s2 = pushNavigationOrigin(s1, fromPath = downloads, toPath = work)
        assertEquals(listOf(null, downloads), s2)

        val pop1 = popNavigationOrigin(s2)
        assertNotNull(pop1)
        assertEquals(downloads, pop1!!.first)
        assertEquals(listOf<String?>(null), pop1.second)

        val pop2 = popNavigationOrigin(pop1.second)
        assertNotNull(pop2)
        assertNull(pop2!!.first)
        assertTrue(pop2.second.isEmpty())

        assertNull(popNavigationOrigin(pop2.second))
    }

    @Test
    fun pushNavigationOrigin_samePathRetryOrSlashVariantDoesNotPushDuplicate() {
        val initial = listOf<String?>(null)
        val unchanged1 = pushNavigationOrigin(
            stack = initial,
            fromPath = "C:\\Users\\Alice\\Downloads",
            toPath = "C:\\Users\\Alice\\Downloads"
        )
        assertEquals(initial, unchanged1)

        val unchanged2 = pushNavigationOrigin(
            stack = initial,
            fromPath = "C:\\Users\\Alice\\Downloads\\",
            toPath = "c:/users/alice/downloads"
        )
        assertEquals(initial, unchanged2)

        val unchangedUnix = pushNavigationOrigin(
            stack = initial,
            fromPath = "/home/alice/",
            toPath = "/home/alice"
        )
        assertEquals(initial, unchangedUnix)

        val unchangedHome = pushNavigationOrigin(
            stack = initial,
            fromPath = null,
            toPath = null
        )
        assertEquals(initial, unchangedHome)
    }

    @Test
    fun pushNavigationOrigin_capsStackDepth() {
        var stack: List<String?> = emptyList()
        stack = pushNavigationOrigin(stack, fromPath = null, toPath = "/a", maxDepth = 3)
        stack = pushNavigationOrigin(stack, fromPath = "/a", toPath = "/b", maxDepth = 3)
        stack = pushNavigationOrigin(stack, fromPath = "/b", toPath = "/c", maxDepth = 3)
        stack = pushNavigationOrigin(stack, fromPath = "/c", toPath = "/d", maxDepth = 3)

        assertEquals(3, stack.size)
        assertEquals(listOf("/a", "/b", "/c"), stack)
    }

    @Test
    fun popNavigationOrigin_emptyStackReturnsNull() {
        assertNull(popNavigationOrigin(emptyList()))
    }

    @Test
    fun normalizeShortcutPathKey_preservesUnixRootAndNormalizesWindowsAndUnixPaths() {
        assertEquals("", normalizeShortcutPathKey(""))
        assertEquals("", normalizeShortcutPathKey("   "))
        assertEquals("/", normalizeShortcutPathKey("/"))
        assertEquals("/", normalizeShortcutPathKey("///"))
        assertEquals("/home/u", normalizeShortcutPathKey("/home/u/"))
        assertEquals("/home/u", normalizeShortcutPathKey(" /home/u "))
        assertEquals("/home/u", normalizeShortcutPathKey("//home//u//"))

        assertEquals(
            normalizeShortcutPathKey("C:\\Users\\Alice\\"),
            normalizeShortcutPathKey("c:/users/alice")
        )
        assertEquals("c:\\users\\alice", normalizeShortcutPathKey("C:\\Users\\Alice\\"))
        assertEquals("c:\\", normalizeShortcutPathKey("C:\\"))
        assertEquals("c:\\", normalizeShortcutPathKey("c:/"))
        assertEquals("c:\\", normalizeShortcutPathKey("C:"))
        assertEquals("d:\\games", normalizeShortcutPathKey("  D:/Games/  "))
        assertEquals("\\\\nas\\share", normalizeShortcutPathKey("\\\\NAS\\Share\\"))
    }

    @Test
    fun resolveVisibleAndHiddenShortcuts_hidingUnwantedDefaultsAndRestoring() {
        val discovered = listOf(
            ShortcutEntry(label = "下载", path = "C:\\Users\\Alice\\Downloads", kind = "downloads"),
            ShortcutEntry(label = "桌面", path = "C:\\Users\\Alice\\Desktop", kind = "desktop"),
            ShortcutEntry(label = "文档", path = "C:\\Users\\Alice\\Documents", kind = "documents")
        )
        val hiddenPrefs = HostShortcutPrefs(
            hiddenPaths = setOf("c:/users/alice/desktop/")
        )

        val visible = resolveVisibleShortcuts(discovered, hiddenPrefs)
        assertEquals(listOf("下载", "文档"), visible.map { it.label })

        val hidden = resolveHiddenShortcuts(discovered, hiddenPrefs)
        assertEquals(listOf("桌面"), hidden.map { it.label })

        // Restoring the hidden entry brings it back to visible
        val restoredPrefs = hiddenPrefs.copy(hiddenPaths = emptySet())
        assertEquals(3, resolveVisibleShortcuts(discovered, restoredPrefs).size)
        assertTrue(resolveHiddenShortcuts(discovered, restoredPrefs).isEmpty())
    }

    @Test
    fun resolveVisibleShortcuts_labelOverridesWorkAcrossDirectChineseAndProxyEnglishLabels() {
        val directDiscovered = listOf(
            ShortcutEntry(label = "下载", path = "C:\\Users\\Alice\\Downloads", kind = "downloads"),
            ShortcutEntry(label = "桌面", path = "C:\\Users\\Alice\\Desktop", kind = "desktop")
        )
        val proxyDiscovered = listOf(
            ShortcutEntry(label = "Downloads", path = "c:/users/alice/downloads/", kind = "downloads"),
            ShortcutEntry(label = "Desktop", path = "C:\\Users\\Alice\\Desktop\\", kind = "desktop")
        )
        val prefs = HostShortcutPrefs(
            labelOverrides = mapOf(
                normalizeShortcutPathKey("C:\\Users\\Alice\\Downloads") to "常用下载"
            )
        )

        val directResolved = resolveVisibleShortcuts(directDiscovered, prefs)
        val proxyResolved = resolveVisibleShortcuts(proxyDiscovered, prefs)

        assertEquals("常用下载", directResolved[0].label)
        assertEquals("桌面", directResolved[1].label)
        assertEquals("常用下载", proxyResolved[0].label)
        assertEquals("Desktop", proxyResolved[1].label)
    }

    @Test
    fun resolveVisibleShortcuts_customOrderPreservedAndNewlyDiscoveredAppended() {
        val discovered = listOf(
            ShortcutEntry(label = "Downloads", path = "/home/u/Downloads", kind = "downloads"),
            ShortcutEntry(label = "Desktop", path = "/home/u/Desktop", kind = "desktop"),
            ShortcutEntry(label = "Documents", path = "/home/u/Documents", kind = "documents"),
            ShortcutEntry(label = "Pictures", path = "/home/u/Pictures", kind = "pictures")
        )
        val prefs = HostShortcutPrefs(
            orderedPaths = listOf(
                "/home/u/Documents/",
                "/home/u/Downloads"
            )
        )

        val resolved = resolveVisibleShortcuts(discovered, prefs)
        assertEquals(
            listOf("Documents", "Downloads", "Desktop", "Pictures"),
            resolved.map { it.label }
        )

        // Resetting defaults restores original discovery order
        val resetResolved = resolveVisibleShortcuts(discovered, HostShortcutPrefs())
        assertEquals(
            listOf("Downloads", "Desktop", "Documents", "Pictures"),
            resetResolved.map { it.label }
        )
    }

    @Test
    fun moveShortcutOrder_reordersAndHandlesOutOfBoundsGracefully() {
        val visible = listOf(
            ShortcutEntry(label = "A", path = "/home/u/A/", kind = "folder"),
            ShortcutEntry(label = "B", path = "/home/u/B", kind = "folder"),
            ShortcutEntry(label = "C", path = "/", kind = "folder")
        )

        val movedUp = moveShortcutOrder(visible, fromIndex = 2, toIndex = 0)
        assertEquals(listOf("/", "/home/u/A", "/home/u/B"), movedUp)

        val movedDown = moveShortcutOrder(visible, fromIndex = 0, toIndex = 1)
        assertEquals(listOf("/home/u/B", "/home/u/A", "/"), movedDown)

        val outOfBounds = moveShortcutOrder(visible, fromIndex = -1, toIndex = 1)
        assertEquals(listOf("/home/u/A", "/home/u/B", "/"), outOfBounds)
    }

    @Test
    fun thumbnailUrlBuilders_buildDirectAndProxyUrlsMatchingBackendContract() {
        val directUrl = ControllerClient.localApiThumbUrl(
            localApiUrl = "http://127.0.0.1:48080/",
            peerId = "win-host-1",
            remotePath = "D:\\Photos\\my cat.jpg",
            token = "tok123",
            maxDim = 160,
            versionKey = "204800-1700000000"
        )
        assertEquals(
            "http://127.0.0.1:48080/local-api/fs/thumb?peer=win-host-1&path=D%3A%5CPhotos%5Cmy%20cat.jpg&w=160&v=204800-1700000000&token=tok123",
            directUrl
        )

        val proxyUrl = ControllerClient.proxyFsThumbUrl(
            controllerUrl = "https://ctrl.example.com/",
            token = "tok123",
            deviceId = "linux-host-1",
            remotePath = "/home/u/clip 1.mp4",
            maxDim = 160,
            versionKey = "1048576-1700000123"
        )
        assertEquals(
            "https://ctrl.example.com/api/v1/proxy-fs/thumb?device=linux-host-1&path=%2Fhome%2Fu%2Fclip%201.mp4&w=160&v=1048576-1700000123&token=tok123",
            proxyUrl
        )

        assertNull(ControllerClient.localApiThumbUrl(null, "win-1", "/a.jpg", "tok"))
        assertNull(ControllerClient.proxyFsThumbUrl("https://ctrl.example.com", "", "win-1", "/a.jpg"))
    }
}
