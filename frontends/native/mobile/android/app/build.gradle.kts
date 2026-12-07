import groovy.json.JsonSlurper

plugins {
    id("com.android.application")
    id("kotlin-android")
    // The Flutter Gradle Plugin must be applied after the Android and Kotlin Gradle plugins.
    id("dev.flutter.flutter-gradle-plugin")
}

val androidVersions = JsonSlurper().parse(rootProject.file("versions.json")) as Map<*, *>

android {
    namespace = "bot.kanto.flutter"
    compileSdk = flutter.compileSdkVersion
    // The bridge library is built against this NDK in the flutter builder shell.
    ndkVersion = androidVersions["ndkVersion"] as String

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = JavaVersion.VERSION_17.toString()
    }

    defaultConfig {
        // Separate from the Dioxus app (bot.kanto.app), so both install side by side.
        applicationId = "bot.kanto.flutter"
        // You can update the following values to match your application needs.
        // For more information, see: https://flutter.dev/to/review-gradle-config.
        // Use the same API as the Rust linker.
        minSdk = androidVersions["minSdk"] as Int
        targetSdk = flutter.targetSdkVersion
        versionCode = flutter.versionCode
        versionName = flutter.versionName
    }

    buildTypes {
        release {
            // TODO: Add your own signing config for the release build.
            // Signing with the debug keys for now, so `flutter run --release` works.
            signingConfig = signingConfigs.getByName("debug")
        }
    }
}

flutter {
    source = "../.."
}
