package tech.lolli.toolbox.widget

import org.json.JSONException
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test

class WidgetReadingsTest {
    private val endpoint = EndpointKey(
        id = "srv-1",
        addr = "https://example.com:3770",
        fallbackAddr = "http://10.0.0.2:3770",
        certSha256 = "abcd",
        allowInsecure = false,
    )

    @Test
    fun encodeAndDecodeRoundTripPreservesNullAndFiniteMetrics() {
        val original = Data(
            reading = WidgetApi.Reading(
                name = "web-01",
                cpu = 37.5,
                mem = null,
                disk = 82.0,
                memText = "-",
                diskText = "40G / 50G",
            ),
            history = listOf(
                WidgetApi.HistoryPoint(cpu = 10.0, memory = 20.0, disk = 30.0, netRx = 1.5, netTx = 2.5),
            ),
            config = WidgetConfig("srv-1", WidgetMetric.MEMORY),
            endpointKey = endpoint,
            at = 1_750_000_000_000L,
        )

        val encoded = WidgetReadings.encode(original)
        val decoded = WidgetReadings.decode(JSONObject(encoded.toString()))
        assertEquals(original.reading, decoded.reading)
        assertEquals(original.history, decoded.history)
        assertEquals(original.config, decoded.config)
        assertEquals(original.endpointKey, decoded.endpointKey)
        assertEquals(original.at, decoded.at)
        assertEquals(original.stale, decoded.stale)
        assertNull(decoded.reading.mem)
    }

    @Test
    fun decodeHandlesExplicitJsonNullForOptionalPercentages() {
        val raw = JSONObject(
            """
            {
              "at": 1750000000000,
              "metric": "CPU",
              "endpoint": {
                "id": "srv-1",
                "addr": "https://example.com:3770",
                "fallbackAddr": null,
                "certSha256": null,
                "allowInsecure": false
              },
              "reading": {
                "name": "web-01",
                "cpu": null,
                "mem": 50.0,
                "disk": null,
                "memText": "4G / 8G",
                "diskText": "-"
              },
              "history": []
            }
            """.trimIndent(),
        )
        val decoded = WidgetReadings.decode(raw)
        assertNull(decoded.reading.cpu)
        assertEquals(50.0, decoded.reading.mem!!, 0.001)
        assertNull(decoded.reading.disk)
        assertNull(decoded.endpointKey.fallbackAddr)
        assertNull(decoded.endpointKey.certSha256)
    }

    @Test
    fun encodeRejectsNonFiniteNumbers() {
        val bad = Data(
            reading = WidgetApi.Reading(
                name = "web-01",
                cpu = Double.NaN,
                mem = null,
                disk = null,
                memText = "-",
                diskText = "-",
            ),
            history = emptyList(),
            config = WidgetConfig("srv-1", WidgetMetric.CPU),
            endpointKey = endpoint,
            at = 1_750_000_000_000L,
        )
        assertThrows(JSONException::class.java) {
            WidgetReadings.encode(bad)
        }
    }
}
