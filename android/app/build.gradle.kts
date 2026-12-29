import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

// Clé de signature gardée hors du projet : la perdre oblige à désinstaller l'appli avant une mise à jour.
val keys = Properties().apply {
    val f = File(System.getenv("RUSTYCAST_SIGNING_PROPERTIES") ?: File(System.getProperty("user.home"), ".rustycast/keystore.properties").path)
    if (f.exists()) f.inputStream().use { load(it) }
}

android {
    namespace = "fr.nova.novacast"
    compileSdk = 37
    defaultConfig {
        applicationId = "fr.nova.novacast"
        minSdk = 26
        targetSdk = 36
        versionCode = 9
        versionName = "0.7.0"
    }
    signingConfigs {
        if (keys.isNotEmpty()) create("release") {
            storeFile = File(keys.getProperty("file"))
            storePassword = keys.getProperty("password")
            keyAlias = keys.getProperty("alias", System.getenv("RUSTYCAST_KEY_ALIAS") ?: "rustycast")
            keyPassword = keys.getProperty("password")
        }
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"))
            signingConfig = signingConfigs.findByName("release")
        }
    }
    buildFeatures { compose = true; buildConfig = true }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    testOptions { unitTests.isIncludeAndroidResources = true }
    lint { warningsAsErrors = false; abortOnError = true }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2026.09.00"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.13.1")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.11.1")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.11.1")
    implementation("com.squareup.okhttp3:okhttp:5.5.1")
    testImplementation("junit:junit:4.13.2")
    testImplementation(platform("androidx.compose:compose-bom:2026.09.00"))
    testImplementation("androidx.compose.ui:ui-test-junit4")
    debugImplementation("androidx.compose.ui:ui-test-manifest")
    testImplementation("org.robolectric:robolectric:4.18.1")
    testImplementation("org.json:json:20250517")
}
