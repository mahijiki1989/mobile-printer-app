// JNI bridge between the BoloType Kotlin code and the tinyasr C API (Apache-2.0, github.com/dkaraush/tinyasr).
#define _GNU_SOURCE
#include <jni.h>
#include <sched.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <android/log.h>
#include "tinyasr.h"
#include "tinylid.h"

#define TAG "BoloNative"
#define LOGI(...) __android_log_print(ANDROID_LOG_INFO, TAG, __VA_ARGS__)

static char g_err[512];

#define FN(name) Java_com_bolotype_app_NativeAsr_##name

// Pins the calling thread to the fastest CPU cores and returns how many were chosen (0: unknown).
JNIEXPORT jint JNICALL FN(pinFastCores)(JNIEnv *env, jclass cls) {
    int cap[CPU_SETSIZE], n = 0, max = 0, chosen = 0;
    for (; n < CPU_SETSIZE; n++) {
        char path[64];
        snprintf(path, sizeof path, "/sys/devices/system/cpu/cpu%d/cpu_capacity", n);
        FILE *f = fopen(path, "r");
        if (f == NULL) break;
        if (fscanf(f, "%d", &cap[n]) != 1) cap[n] = 0;
        fclose(f);
        if (cap[n] > max) max = cap[n];
    }
    if (max <= 0) return 0;
    // First the big cores (>= 90% of the largest); if that is a single prime core, take the next tier too.
    int pct = 90;
    for (int pass = 0; pass < 2; pass++) {
        chosen = 0;
        for (int i = 0; i < n; i++) if (cap[i] * 100 >= max * pct) chosen++;
        if (chosen >= 2) break;
        pct = 60;
    }
    cpu_set_t set;
    CPU_ZERO(&set);
    for (int i = 0; i < n; i++) if (cap[i] * 100 >= max * pct) CPU_SET(i, &set);
    if (chosen > 0 && sched_setaffinity(0, sizeof set, &set) != 0) {
        LOGI("sched_setaffinity failed: not pinned");
        chosen = chosen > 2 ? 2 : chosen;
    }
    if (chosen > 4) chosen = 4;
    LOGI("pinned to %d fast cores (of %d)", chosen, n);
    return chosen;
}

JNIEXPORT jstring JNICALL FN(lastError)(JNIEnv *env, jclass cls) { return (*env)->NewStringUTF(env, g_err); }

JNIEXPORT jint JNICALL FN(version)(JNIEnv *env, jclass cls) { return (jint)tinyasr_version(); }

JNIEXPORT jlong JNICALL FN(loadModel)(JNIEnv *env, jclass cls, jstring asrPath, jstring vadPath) {
    const char *a = (*env)->GetStringUTFChars(env, asrPath, NULL);
    const char *v = (*env)->GetStringUTFChars(env, vadPath, NULL);
    g_err[0] = 0;
    tinyasr_models *m = tinyasr_load_file(a, v, g_err, sizeof g_err);
    (*env)->ReleaseStringUTFChars(env, asrPath, a);
    (*env)->ReleaseStringUTFChars(env, vadPath, v);
    return (jlong)(intptr_t)m;
}

JNIEXPORT void JNICALL FN(setThreads)(JNIEnv *env, jclass cls, jlong m, jint n) {
    tinyasr_set_threads((tinyasr_models *)(intptr_t)m, (uint32_t)n);
}

JNIEXPORT void JNICALL FN(freeModel)(JNIEnv *env, jclass cls, jlong m) { tinyasr_free((tinyasr_models *)(intptr_t)m); }

JNIEXPORT jstring JNICALL FN(modelLangs)(JNIEnv *env, jclass cls, jlong mp) {
    tinyasr_models *m = (tinyasr_models *)(intptr_t)mp;
    char buf[512];
    buf[0] = 0;
    uint32_t c = tinyasr_lang_count(m);
    for (uint32_t i = 0; i < c; i++) {
        const char *l = tinyasr_lang(m, i);
        if (!l) continue;
        if (buf[0]) strncat(buf, ",", sizeof buf - strlen(buf) - 1);
        strncat(buf, l, sizeof buf - strlen(buf) - 1);
    }
    return (*env)->NewStringUTF(env, buf);
}

JNIEXPORT jlong JNICALL FN(sessionNew)(JNIEnv *env, jclass cls, jlong m, jstring lang, jint beam) {
    const char *l = (*env)->GetStringUTFChars(env, lang, NULL);
    g_err[0] = 0;
    tinyasr_session *s = tinyasr_session_new((tinyasr_models *)(intptr_t)m, l, NULL, (uint32_t)beam, 0, g_err, sizeof g_err);
    (*env)->ReleaseStringUTFChars(env, lang, l);
    return (jlong)(intptr_t)s;
}

static jstring to_jstring(JNIEnv *env, const char *s) {
    if (s == NULL) return NULL;
    // Build from bytes so that any UTF-8 (including 4-byte sequences) survives: NewStringUTF wants modified UTF-8.
    size_t len = strlen(s);
    jbyteArray bytes = (*env)->NewByteArray(env, (jsize)len);
    (*env)->SetByteArrayRegion(env, bytes, 0, (jsize)len, (const jbyte *)s);
    jclass strCls = (*env)->FindClass(env, "java/lang/String");
    jmethodID ctor = (*env)->GetMethodID(env, strCls, "<init>", "([BLjava/lang/String;)V");
    jstring enc = (*env)->NewStringUTF(env, "UTF-8");
    jstring out = (jstring)(*env)->NewObject(env, strCls, ctor, bytes, enc);
    (*env)->DeleteLocalRef(env, bytes);
    (*env)->DeleteLocalRef(env, enc);
    (*env)->DeleteLocalRef(env, strCls);
    return out;
}

JNIEXPORT jstring JNICALL FN(sessionPush)(JNIEnv *env, jclass cls, jlong s, jfloatArray pcm, jint n) {
    jfloat *p = (*env)->GetFloatArrayElements(env, pcm, NULL);
    const char *r = tinyasr_session_push((tinyasr_session *)(intptr_t)s, p, (size_t)n);
    (*env)->ReleaseFloatArrayElements(env, pcm, p, JNI_ABORT);
    return to_jstring(env, r);
}

JNIEXPORT jstring JNICALL FN(sessionFinish)(JNIEnv *env, jclass cls, jlong s) {
    return to_jstring(env, tinyasr_session_finish((tinyasr_session *)(intptr_t)s));
}

JNIEXPORT void JNICALL FN(sessionFree)(JNIEnv *env, jclass cls, jlong s) {
    tinyasr_session_free((tinyasr_session *)(intptr_t)s);
}

JNIEXPORT jlong JNICALL FN(lidLoad)(JNIEnv *env, jclass cls, jbyteArray lid, jbyteArray vad, jint threads) {
    jsize ln = (*env)->GetArrayLength(env, lid);
    jbyte *lb = (*env)->GetByteArrayElements(env, lid, NULL);
    TinylidModel *m = tinylid_load((const uint8_t *)lb, (size_t)ln);
    (*env)->ReleaseByteArrayElements(env, lid, lb, JNI_ABORT);
    if (m == NULL) return 0;
    if (vad != NULL) {
        jsize vn = (*env)->GetArrayLength(env, vad);
        jbyte *vb = (*env)->GetByteArrayElements(env, vad, NULL);
        tinylid_set_vad(m, (const uint8_t *)vb, (size_t)vn);
        (*env)->ReleaseByteArrayElements(env, vad, vb, JNI_ABORT);
    }
    if (threads > 1) tinylid_set_threads(m, (uint32_t)threads);
    return (jlong)(intptr_t)m;
}

// Returns "code|probability", or null when no speech was heard.
JNIEXPORT jstring JNICALL FN(lidDetect)(JNIEnv *env, jclass cls, jlong m, jfloatArray pcm, jint n, jstring candidates) {
    const char *c = (*env)->GetStringUTFChars(env, candidates, NULL);
    jfloat *p = (*env)->GetFloatArrayElements(env, pcm, NULL);
    char lang[32];
    float prob = 0;
    int r = tinylid_detect((TinylidModel *)(intptr_t)m, p, (size_t)n, c, lang, sizeof lang, &prob);
    (*env)->ReleaseFloatArrayElements(env, pcm, p, JNI_ABORT);
    (*env)->ReleaseStringUTFChars(env, candidates, c);
    if (r != 1) return NULL;
    char out[64];
    snprintf(out, sizeof out, "%s|%.4f", lang, prob);
    return (*env)->NewStringUTF(env, out);
}

JNIEXPORT void JNICALL FN(lidFree)(JNIEnv *env, jclass cls, jlong m) { tinylid_free((TinylidModel *)(intptr_t)m); }
