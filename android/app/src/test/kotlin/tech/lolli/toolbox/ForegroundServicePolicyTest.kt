package tech.lolli.toolbox

import android.app.Service
import android.content.pm.ServiceInfo
import android.os.Build
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.w3c.dom.Element
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory

class ForegroundServicePolicyTest {
    private val registeredOwners = mutableListOf<Int>()

    @Before
    fun setUp() {
        ForegroundService.resetStartBlockForTesting()
        ForegroundService.clearOwnerStates()
    }

    @After
    fun tearDown() {
        for (owner in registeredOwners) {
            ForegroundService.unregisterApp(owner)
        }
        registeredOwners.clear()
        ForegroundService.clearOwnerStates()
        ForegroundService.resetStartBlockForTesting()
    }

    @Test
    fun startTypeUsesSpecialUseOnlyOnApi34AndAbove() {
        assertNull(ForegroundServicePolicy.startType(Build.VERSION_CODES.P))
        assertNull(ForegroundServicePolicy.startType(Build.VERSION_CODES.Q))
        assertNull(ForegroundServicePolicy.startType(Build.VERSION_CODES.TIRAMISU))
        assertEquals(
            ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE,
            ForegroundServicePolicy.startType(Build.VERSION_CODES.UPSIDE_DOWN_CAKE),
        )
        assertEquals(
            ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE,
            ForegroundServicePolicy.startType(Build.VERSION_CODES.VANILLA_ICE_CREAM),
        )
        assertEquals(
            ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE,
            ForegroundServicePolicy.startType(Build.VERSION_CODES.BAKLAVA),
        )
    }

    @Test
    fun startRestrictionMatchesBlockReasonAndLifecycle() {
        assertFalse(
            ForegroundServicePolicy.isStartRestricted(
                isForeground = false,
                startBlock = ForegroundStartBlock.NONE,
            ),
        )
        assertTrue(
            ForegroundServicePolicy.isStartRestricted(
                isForeground = false,
                startBlock = ForegroundStartBlock.BACKGROUND_ONLY,
            ),
        )
        assertFalse(
            ForegroundServicePolicy.isStartRestricted(
                isForeground = true,
                startBlock = ForegroundStartBlock.BACKGROUND_ONLY,
            ),
        )
        assertTrue(
            ForegroundServicePolicy.isStartRestricted(
                isForeground = false,
                startBlock = ForegroundStartBlock.UNTIL_RESUME,
            ),
        )
        assertTrue(
            ForegroundServicePolicy.isStartRestricted(
                isForeground = true,
                startBlock = ForegroundStartBlock.UNTIL_RESUME,
            ),
        )
        assertTrue(
            ForegroundServicePolicy.isStartRestricted(
                isForeground = false,
                startBlock = ForegroundStartBlock.PERMANENT,
            ),
        )
        assertTrue(
            ForegroundServicePolicy.isStartRestricted(
                isForeground = true,
                startBlock = ForegroundStartBlock.PERMANENT,
            ),
        )
    }

    @Test
    fun stopAndStickyDecisionsMatchStartOutcome() {
        assertTrue(ForegroundServicePolicy.shouldStopOnStartError(isFgStarted = false, isFatalError = false))
        assertTrue(ForegroundServicePolicy.shouldStopOnStartError(isFgStarted = false, isFatalError = true))
        assertTrue(ForegroundServicePolicy.shouldStopOnStartError(isFgStarted = true, isFatalError = true))
        assertFalse(ForegroundServicePolicy.shouldStopOnStartError(isFgStarted = true, isFatalError = false))

        assertEquals(Service.START_STICKY, ForegroundServicePolicy.startCommandReturn(keepSticky = true))
        assertEquals(Service.START_NOT_STICKY, ForegroundServicePolicy.startCommandReturn(keepSticky = false))
    }

    @Test
    fun startBlockEscalatesAndClearsOnlyNonPermanentReasonsOnResume() {
        assertEquals(ForegroundStartBlock.NONE, ForegroundService.startBlock)
        assertFalse(ForegroundService.isStartBlocked)

        ForegroundService.markStartBlocked(ForegroundStartBlock.BACKGROUND_ONLY)
        assertEquals(ForegroundStartBlock.BACKGROUND_ONLY, ForegroundService.startBlock)
        assertTrue(ForegroundService.isStartBlocked)

        ForegroundService.markStartBlocked(ForegroundStartBlock.UNTIL_RESUME)
        assertEquals(ForegroundStartBlock.UNTIL_RESUME, ForegroundService.startBlock)
        ForegroundService.markStartBlocked(ForegroundStartBlock.BACKGROUND_ONLY)
        assertEquals(ForegroundStartBlock.UNTIL_RESUME, ForegroundService.startBlock)

        ForegroundService.clearStartBlockOnResume()
        assertEquals(ForegroundStartBlock.NONE, ForegroundService.startBlock)

        ForegroundService.markStartBlocked(ForegroundStartBlock.PERMANENT)
        ForegroundService.clearStartBlockOnResume()
        assertEquals(ForegroundStartBlock.PERMANENT, ForegroundService.startBlock)

        ForegroundService.resetStartBlockForTesting()
        ForegroundService.markStartBlocked(ForegroundStartBlock.BACKGROUND_ONLY)
        ForegroundService.clearBackgroundStartBlock()
        assertEquals(ForegroundStartBlock.NONE, ForegroundService.startBlock)

        ForegroundService.markStartBlocked(ForegroundStartBlock.UNTIL_RESUME)
        ForegroundService.clearBackgroundStartBlock()
        assertEquals(ForegroundStartBlock.UNTIL_RESUME, ForegroundService.startBlock)

        ForegroundService.markStartBlocked(ForegroundStartBlock.PERMANENT)
        ForegroundService.clearBackgroundStartBlock()
        assertEquals(ForegroundStartBlock.PERMANENT, ForegroundService.startBlock)
    }

    @Test
    fun actionsAreScopedToPackageName() {
        val pkg = "tech.lolli.toolbox.debug"
        assertEquals("$pkg.ACTION_UPDATE_SESSIONS", ForegroundService.actionUpdateSessions(pkg))
        assertEquals("$pkg.ACTION_STOP_SERVICE", ForegroundService.actionStopService(pkg))
        assertEquals("$pkg.ACTION_STOP_FOREGROUND", ForegroundService.actionStopForeground(pkg))
        assertEquals("$pkg.EXTRA_FOREGROUND_START", ForegroundService.extraForegroundStart(pkg))
        assertEquals("$pkg.EXTRA_OWNER_ID", ForegroundService.extraOwnerId(pkg))
    }

    /**
     * Multi-activity coordination: an idle second activity stopping or closing
     * never drops the first activity's sessions, and a session-holding second
     * activity closing drops its own sessions immediately without any Dart IPC.
     */
    @Test
    fun oneOfTwoActivitiesLeavesTheServiceToTheOther() {
        val first = ForegroundService.nextOwnerId().also(registeredOwners::add)
        val second = ForegroundService.nextOwnerId().also(registeredOwners::add)
        val calls = mutableListOf<String>()
        assertFalse(ForegroundService.hasApp)
        ForegroundService.registerApp(first) { calls.add("stop first") }
        ForegroundService.registerApp(second) { calls.add("stop second") }

        ForegroundService.stopAllConnections()
        assertEquals(listOf("stop first", "stop second"), calls)
        calls.clear()

        val s1 = ForegroundService.SessionItem("s1", "Prod", "root@prod", 1000L, "connected")
        val s2 = ForegroundService.SessionItem("s2", "Dev", "root@dev", 2000L, "connected")
        ForegroundService.updateOwnerState(first, OwnerState(sessions = listOf(s1), keepAlive = false))
        val mergedBoth = ForegroundService.updateOwnerState(second, OwnerState(sessions = listOf(s2), keepAlive = false))
        assertEquals(listOf(s1, s2), mergedBoth.sessions)

        // Idle second activity calling stopService only removes its own sessions.
        val afterSecondStop = ForegroundService.removeOwnerState(second)
        assertEquals(listOf(s1), afterSecondStop.sessions)
        assertFalse(afterSecondStop.keepAlive)

        // Second activity holding a session closes while first is idle -> drops s2 cleanly.
        ForegroundService.removeOwnerState(first)
        ForegroundService.updateOwnerState(second, OwnerState(sessions = listOf(s2), keepAlive = false))
        val wasLast = ForegroundService.unregisterApp(second)
        assertFalse(ForegroundServicePolicy.endsWithActivity(wasLast, isChangingConfigurations = false))
        assertTrue(ForegroundService.hasApp)
        val afterSecondDestroyed = ForegroundService.mergedOwnerState()
        assertTrue(afterSecondDestroyed.sessions.isEmpty())
        assertFalse(afterSecondDestroyed.keepAlive)

        // Late update from an already-unregistered activity is ignored.
        val afterLateUpdate = ForegroundService.updateOwnerState(second, OwnerState(sessions = listOf(s2), keepAlive = true))
        assertTrue(afterLateUpdate.sessions.isEmpty())
        assertFalse(afterLateUpdate.keepAlive)

        // Not there any more: nothing ends with it a second time.
        assertFalse(ForegroundService.unregisterApp(second))

        assertTrue(ForegroundService.unregisterApp(first))
        assertFalse(ForegroundService.hasApp)
    }

    /** Swiped out of Recents: the engine goes with its activity, the process does not. */
    @Test
    fun theServiceEndsWithTheLastActivity() {
        assertTrue(ForegroundServicePolicy.endsWithActivity(wasLast = true, isChangingConfigurations = false))
        assertFalse(ForegroundServicePolicy.endsWithActivity(wasLast = false, isChangingConfigurations = false))
        // About to come back.
        assertFalse(ForegroundServicePolicy.endsWithActivity(wasLast = true, isChangingConfigurations = true))
    }

    @Test
    fun manifestDeclaresSpecialUseWithSubtypeProperty() {
        val manifest = findManifest()
        val factory = DocumentBuilderFactory.newInstance().apply { isNamespaceAware = true }
        val doc = factory.newDocumentBuilder().parse(manifest)
        val androidNs = "http://schemas.android.com/apk/res/android"

        val permissions = doc.getElementsByTagName("uses-permission")
        val permissionNames = (0 until permissions.length)
            .map { (permissions.item(it) as Element).getAttributeNS(androidNs, "name") }
            .toSet()
        assertTrue(permissionNames.contains("android.permission.FOREGROUND_SERVICE_SPECIAL_USE"))
        assertFalse(permissionNames.contains("android.permission.FOREGROUND_SERVICE_DATA_SYNC"))
        assertFalse(permissionNames.any { it.endsWith(".permission.INTERNAL_BROADCAST") })

        val declaredPermissions = doc.getElementsByTagName("permission")
        assertEquals(0, declaredPermissions.length)

        val actions = doc.getElementsByTagName("action")
        val actionNames = (0 until actions.length)
            .map { (actions.item(it) as Element).getAttributeNS(androidNs, "name") }
        assertFalse(actionNames.any { it.startsWith("tech.lolli.toolbox.") })
        assertFalse(actionNames.contains("\${applicationId}.UPDATE_WIDGET"))
        assertFalse(actionNames.contains("miui.appwidget.action.APPWIDGET_UPDATE"))

        val services = doc.getElementsByTagName("service")
        val fgService = (0 until services.length)
            .map { services.item(it) as Element }
            .firstOrNull { it.getAttributeNS(androidNs, "name") == ".ForegroundService" }
        assertNotNull("Expected .ForegroundService element", fgService)
        assertEquals("specialUse", fgService!!.getAttributeNS(androidNs, "foregroundServiceType"))

        val properties = fgService.getElementsByTagName("property")
        val subtypeProp = (0 until properties.length)
            .map { properties.item(it) as Element }
            .firstOrNull {
                it.getAttributeNS(androidNs, "name") == "android.app.PROPERTY_SPECIAL_USE_FGS_SUBTYPE"
            }
        assertNotNull("Expected PROPERTY_SPECIAL_USE_FGS_SUBTYPE property", subtypeProp)
        val subtypeValue = subtypeProp!!.getAttributeNS(androidNs, "value")
        assertTrue("Subtype value must not be blank", subtypeValue.isNotBlank())
        val lower = subtypeValue.lowercase()
        for (restricted in listOf("sync", "upload", "download", "backup")) {
            assertFalse("Subtype value should avoid '$restricted'", lower.contains(restricted))
        }
    }

    private fun findManifest(): File {
        val candidates = listOf(
            File("src/main/AndroidManifest.xml"),
            File("android/app/src/main/AndroidManifest.xml"),
        )
        return candidates.firstOrNull(File::isFile)
            ?: error("Could not locate AndroidManifest.xml from ${File(".").absolutePath}")
    }
}
