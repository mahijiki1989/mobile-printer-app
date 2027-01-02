package com.bolotype.app

/** Thin JNI wrapper over the tinyasr C API (see native/bolo_jni.c). Not thread-safe: call from AsrEngine's thread. */
object NativeAsr {
    init {
        System.loadLibrary("bolo")
    }

    @JvmStatic external fun pinFastCores(): Int
    @JvmStatic external fun lastError(): String
    @JvmStatic external fun version(): Int
    @JvmStatic external fun loadModel(asrPath: String, vadPath: String): Long
    @JvmStatic external fun setThreads(model: Long, threads: Int)
    @JvmStatic external fun freeModel(model: Long)
    @JvmStatic external fun modelLangs(model: Long): String
    @JvmStatic external fun sessionNew(model: Long, lang: String, beam: Int): Long
    @JvmStatic external fun sessionPush(session: Long, pcm: FloatArray, n: Int): String?
    @JvmStatic external fun sessionFinish(session: Long): String?
    @JvmStatic external fun sessionFree(session: Long)
    @JvmStatic external fun lidLoad(lid: ByteArray, vad: ByteArray?, threads: Int): Long
    @JvmStatic external fun lidDetect(lid: Long, pcm: FloatArray, n: Int, candidates: String): String?
    @JvmStatic external fun lidFree(lid: Long)
}
