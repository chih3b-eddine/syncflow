plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

val appVersion = rootProject.file("../../VERSION").readText().trim()
val keystore: String? = System.getenv("SYNCFLOW_KEYSTORE")

android {
    namespace = "com.syncflow.app"
    compileSdk = 35
    defaultConfig {
        applicationId = "com.syncflow.app"
        minSdk = 30
        targetSdk = 35
        // 1.2.3 -> 10203, so later releases install over earlier ones.
        // At least 1: Android rejects 0, which the 0.0.0 placeholder gives.
        versionCode = appVersion.substringBefore('-').split('.')
            .fold(0) { code, part -> code * 100 + part.toInt() }
            .coerceAtLeast(1)
        versionName = appVersion
        ndk { abiFilters += "arm64-v8a" }
    }
    signingConfigs {
        if (!keystore.isNullOrBlank()) {
            create("release") {
                storeFile = file(keystore)
                storePassword = System.getenv("SYNCFLOW_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("SYNCFLOW_KEY_ALIAS")
                keyPassword = System.getenv("SYNCFLOW_KEY_PASSWORD")
            }
        }
    }
    buildTypes {
        getByName("release") {
            // Minification stays off: UniFFI/JNA rely on reflection.
            isMinifyEnabled = false
            signingConfig = signingConfigs.findByName("release")
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    buildFeatures { compose = true }
    // Exceptions are in lint.xml.
    lint { warningsAsErrors = true }
    // The checked-in UniFFI bindings are compiled directly.
    sourceSets["main"].java.srcDir("../../../crates/sync-engine/bindings/kotlin")
}

dependencies {
    implementation("net.java.dev.jna:jna:5.19.1@aar")
    implementation("androidx.activity:activity-compose:1.9.3")
    implementation("androidx.compose.animation:animation")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.core:core-ktx:1.20.0")
    implementation("androidx.lifecycle:lifecycle-viewmodel-ktx:2.8.7")
    implementation("androidx.work:work-runtime-ktx:2.12.0")
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
    implementation(platform("androidx.compose:compose-bom:2026.12.00"))
    implementation("androidx.compose.material3:material3")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.11.0")
    testImplementation("junit:junit:4.13.2")
}
