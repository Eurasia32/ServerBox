package tech.lolli.toolbox

import android.content.Context
import android.content.Intent

/**
 * Brings the app forward from outside its own screens: a notification, the
 * Quick Settings tile, a share.
 *
 * Reordered rather than only started. With something else on top of
 * [MainActivity] in the app's task — the system file picker, a sign-in —
 * `singleTop` does not apply, and a plain start makes a second activity with a
 * second engine: it opens the same database, finds nothing connected and stops
 * the service that holds the first one's sessions. What is above it stays,
 * which clearing the task to it would not do.
 */
internal fun openAppIntent(context: Context): Intent =
    Intent(context, MainActivity::class.java).addFlags(
        Intent.FLAG_ACTIVITY_NEW_TASK or
            Intent.FLAG_ACTIVITY_REORDER_TO_FRONT or
            Intent.FLAG_ACTIVITY_SINGLE_TOP,
    )
