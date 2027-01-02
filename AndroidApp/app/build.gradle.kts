plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

// Firebase config (FCM) holds personal values, so it is not stored in the repo. Apply the plugin only when the file exists,
// otherwise the app still builds and only push notifications are unavailable.
if (file("google-services.json").exists()) {
    apply(plugin = "com.google.gms.google-services")
}

android {
    namespace = "kr.airis.app"
    compileSdk { version = release(37) { minorApiLevel = 2 } }
    buildToolsVersion = "37.0.0"

    defaultConfig {
        applicationId = "jyc8369.airis.app"
        minSdk = 29
        targetSdk = 37
        versionCode = 14
        versionName = "0.1.10"
    }

    // Kept in the ignored local/ dir so that later builds install over earlier ones.
    signingConfigs {
        // If local/debug.keystore exists, sign with that key so reinstalls keep working. Otherwise use the SDK default debug key.
        val localKeystore = rootProject.file("local/debug.keystore")
        if (localKeystore.exists()) {
            getByName("debug") {
                storeFile = localKeystore
                storePassword = "android"
                keyAlias = "androiddebugkey"
                keyPassword = "android"
            }
        }
    }

    // Release key: sign release builds only when both local/release.keystore and local/release.pass exist.
    val releaseKey = rootProject.file("local/release.keystore")
    val releasePass = rootProject.file("local/release.pass")
    if (releaseKey.exists() && releasePass.exists()) {
        val release = signingConfigs.create("release") {
            storeFile = releaseKey
            storePassword = releasePass.readText().trim()
            keyAlias = "airis"
            keyPassword = releasePass.readText().trim()
        }
        buildTypes.getByName("release").signingConfig = release
    }

    buildFeatures { compose = true }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    testOptions { unitTests.isIncludeAndroidResources = true }
}

dependencies {
    implementation(project(":core"))
    val bom = platform("androidx.compose:compose-bom:2026.12.00")
    implementation(bom)
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.13.1")
    implementation("androidx.core:core-ktx:1.20.0")
    implementation("androidx.lifecycle:lifecycle-process:2.11.1")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.11.0")
    implementation(platform("com.google.firebase:firebase-bom:35.3.0"))
    implementation("com.google.firebase:firebase-messaging")
    // The legacy Fragment pulled in by Firebase does not match the permission request API, so the release lint check blocks it.
    implementation("androidx.fragment:fragment:1.8.9")

    testImplementation("junit:junit:4.13.2")
    testImplementation("org.robolectric:robolectric:4.18.1")
    testImplementation(bom)
    testImplementation("androidx.compose.ui:ui-test-junit4")
    debugImplementation("androidx.compose.ui:ui-test-manifest")
}
