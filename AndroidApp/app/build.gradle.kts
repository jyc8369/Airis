plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

// 푸시(FCM)용 설정 파일은 개인 값이라 저장소에 두지 않는다. 파일이 있을 때만 플러그인을 적용하고,
// 없으면 앱은 그대로 빌드되며 푸시만 쓸 수 없다.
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
        versionCode = 7
        versionName = "0.1.3"
    }

    // Kept in the ignored local/ dir so that later builds install over earlier ones.
    signingConfigs {
        // local/debug.keystore가 있으면 그 키로 서명한다(덮어 설치 유지). 없으면 SDK 기본 debug 키를 쓴다.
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

    // 배포용 키: local/release.keystore와 local/release.pass가 있을 때만 release 빌드에 서명한다.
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
    // Firebase가 끌어오는 옛 Fragment는 권한 요청 API와 맞지 않아 release 검사가 막는다.
    implementation("androidx.fragment:fragment:1.8.9")

    testImplementation("junit:junit:4.13.2")
    testImplementation("org.robolectric:robolectric:4.18.1")
    testImplementation(bom)
    testImplementation("androidx.compose.ui:ui-test-junit4")
    debugImplementation("androidx.compose.ui:ui-test-manifest")
}
