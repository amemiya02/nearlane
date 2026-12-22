plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.kotlin.serialization)
}

/** The Android that tests run on. Resolved here so that tests need no network of their own. */
val robolectricSdk = configurations.create("robolectricSdk") { isTransitive = false }

android {
    namespace = "app.nearlane.android"
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }

    defaultConfig {
        applicationId = "app.nearlane.android"
        minSdk = 30
        targetSdk = 36
        versionCode = 6
        versionName = "0.2.0"
        ndk { abiFilters += "arm64-v8a" }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"))
        }
    }

    buildFeatures { compose = true }

    androidResources {
        localeFilters += listOf("en", "zh-rCN")
        generateLocaleConfig = true
    }

    // The app is downloaded directly, so a small file matters more than saving a copy on the device.
    packaging { jniLibs.useLegacyPackaging = true }

    testOptions {
        unitTests {
            isIncludeAndroidResources = true
            all { test ->
                val sdk = robolectricSdk.elements.map { it.single().asFile.parent }
                val states = rootDir.resolve("../../tests/ui-states")
                val pictures = layout.buildDirectory.dir("pictures").get()
                test.inputs.files(robolectricSdk)
                test.inputs.dir(states)
                test.jvmArgumentProviders += CommandLineArgumentProvider {
                    listOf(
                        "-Drobolectric.offline=true",
                        "-Drobolectric.dependency.dir=${sdk.get()}",
                        "-Dnearlane.states=$states",
                        "-Dnearlane.pictures=$pictures",
                    )
                }
                test.maxHeapSize = "2g"
            }
        }
    }
}

dependencies {
    implementation(libs.androidx.core)
    implementation(libs.androidx.activity.compose)
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.material3)
    implementation(libs.compose.navigation.suite)
    implementation(libs.compose.adaptive.navigation)
    implementation(libs.kotlinx.serialization.json)
    implementation(libs.camera.camera2)
    implementation(libs.camera.lifecycle)
    implementation(libs.camera.compose)
    implementation(libs.zxing.core)

    testImplementation(libs.junit)
    testImplementation(libs.robolectric)
    robolectricSdk(libs.robolectric.sdk)
}
