package tech.lolli.toolbox.widget

import android.content.Context
import android.text.format.DateFormat
import android.text.format.DateUtils
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject

/**
 * The last reading each placed widget showed.
 *
 * Kept outside the process, which Android reclaims between two updates: a
 * refresh that then fails has nothing in memory to leave on screen, and would
 * replace the reading with "Network error" for as long as the agent is out of
 * reach. No credential is in here; the list of servers in app preferences says
 * as much about them ([WidgetStore]).
 */
internal object WidgetReadings {
    private const val TAG = "WidgetReadings"
    private const val PREFS = "sbm_widget_readings"

    fun save(context: Context, appWidgetId: Int, data: Data) {
        val text = try {
            encode(data).toString()
        } catch (e: Exception) {
            // A number JSON has no word for. None is better than an older one.
            Log.w(TAG, "not kept: ${e.message}")
            return forget(context, appWidgetId)
        }
        prefs(context).edit().putString(key(appWidgetId), text).apply()
    }

    fun load(context: Context, appWidgetId: Int): Data? {
        val text = prefs(context).getString(key(appWidgetId), null) ?: return null
        return try {
            decode(JSONObject(text))
        } catch (e: Exception) {
            Log.w(TAG, "unreadable: ${e.message}")
            forget(context, appWidgetId)
            null
        }
    }

    fun forget(context: Context, appWidgetId: Int) {
        prefs(context).edit().remove(key(appWidgetId)).apply()
    }

    private fun prefs(context: Context) = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    private fun key(appWidgetId: Int) = "widget_$appWidgetId"

    internal fun encode(data: Data) = JSONObject()
        .put("at", data.at)
        .put("metric", data.config.metric.name)
        .put(
            "endpoint",
            JSONObject()
                .put("id", data.endpointKey.id)
                .put("addr", data.endpointKey.addr)
                .putOpt("fallbackAddr", data.endpointKey.fallbackAddr)
                .putOpt("certSha256", data.endpointKey.certSha256)
                .put("allowInsecure", data.endpointKey.allowInsecure),
        )
        .put(
            "reading",
            JSONObject()
                .put("name", data.reading.name)
                .putOpt("cpu", data.reading.cpu)
                .putOpt("mem", data.reading.mem)
                .putOpt("disk", data.reading.disk)
                .put("memText", data.reading.memText)
                .put("diskText", data.reading.diskText),
        )
        .put(
            "history",
            JSONArray().apply {
                for (p in data.history) {
                    put(JSONArray().put(p.cpu).put(p.memory).put(p.disk).put(p.netRx).put(p.netTx))
                }
            },
        )

    internal fun decode(json: JSONObject): Data {
        val endpoint = json.getJSONObject("endpoint")
        val reading = json.getJSONObject("reading")
        val history = json.getJSONArray("history")
        val id = endpoint.getString("id")
        return Data(
            reading = WidgetApi.Reading(
                name = reading.getString("name"),
                cpu = reading.doubleOrNull("cpu"),
                mem = reading.doubleOrNull("mem"),
                disk = reading.doubleOrNull("disk"),
                memText = reading.getString("memText"),
                diskText = reading.getString("diskText"),
            ),
            history = (0 until history.length()).map { i ->
                val p = history.getJSONArray(i)
                WidgetApi.HistoryPoint(
                    cpu = p.getDouble(0),
                    memory = p.getDouble(1),
                    disk = p.getDouble(2),
                    netRx = p.getDouble(3),
                    netTx = p.getDouble(4),
                )
            },
            config = WidgetConfig(id, WidgetMetric.from(json.getString("metric"))),
            endpointKey = EndpointKey(
                id = id,
                addr = endpoint.getString("addr"),
                fallbackAddr = endpoint.optStringOrNull("fallbackAddr"),
                certSha256 = endpoint.optStringOrNull("certSha256"),
                allowInsecure = endpoint.getBoolean("allowInsecure"),
            ),
            at = json.getLong("at"),
        )
    }

    private fun JSONObject.doubleOrNull(key: String): Double? =
        if (has(key) && !isNull(key)) getDouble(key) else null
}

/** When a reading was taken: the time today, the day before that. */
internal fun readingTime(context: Context, at: Long): String =
    if (DateUtils.isToday(at)) {
        DateFormat.getTimeFormat(context).format(java.util.Date(at))
    } else {
        DateUtils.formatDateTime(
            context,
            at,
            DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_NO_YEAR or DateUtils.FORMAT_ABBREV_MONTH,
        )
    }
