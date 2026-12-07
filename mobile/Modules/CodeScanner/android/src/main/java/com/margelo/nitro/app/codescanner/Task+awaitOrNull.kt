package com.margelo.nitro.app.codescanner

import com.google.android.gms.tasks.Task
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.suspendCancellableCoroutine

/** Waits for a Play services task; a canceled task gives null. */
internal suspend fun <T> Task<T>.awaitOrNull(): T? = suspendCancellableCoroutine { continuation ->
  addOnSuccessListener { continuation.resume(it) }
  addOnCanceledListener { continuation.resume(null) }
  addOnFailureListener { continuation.resumeWithException(it) }
}
