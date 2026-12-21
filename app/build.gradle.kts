plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

val velodyVersionName = providers.gradleProperty("VELODY_VERSION_NAME").get()
val velodyVersionCode = providers.gradleProperty("VELODY_VERSION_CODE").get().toInt()
val releaseStoreFile = System.getenv("VELODY_KEYSTORE_PATH")
val releaseStorePassword = System.getenv("VELODY_KEYSTORE_PASSWORD")
val releaseKeyAlias = System.getenv("VELODY_KEY_ALIAS")
val releaseKeyPassword = System.getenv("VELODY_KEY_PASSWORD")
val hasReleaseSigning = !releaseStoreFile.isNullOrBlank() && !releaseStorePassword.isNullOrBlank() &&
        !releaseKeyAlias.isNullOrBlank() && !releaseKeyPassword.isNullOrBlank()
android {
    namespace = "io.github.yhzion.velody"
    compileSdk { version = release(37) { minorApiLevel = 1 } }
    defaultConfig {
        applicationId = "io.github.yhzion.velody"
        minSdk = 30
        targetSdk = 37
        versionCode = velodyVersionCode
        versionName = velodyVersionName
    }
    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = file(releaseStoreFile!!)
                storePassword = releaseStorePassword!!
                keyAlias = releaseKeyAlias!!
                keyPassword = releaseKeyPassword!!
            }
        }
    }
    buildTypes {
        debug {
            applicationIdSuffix = ".debug"
            versionNameSuffix = "-debug"
        }
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.findByName("release")
        }
    }
    buildFeatures { compose = true }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2026.12.00"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.activity:activity-compose:1.13.0")
    implementation("androidx.camera:camera-core:1.6.2")
    implementation("androidx.camera:camera-camera2:1.6.2")
    implementation("androidx.camera:camera-lifecycle:1.6.2")
    implementation("androidx.camera:camera-view:1.6.2")
    implementation("org.tensorflow:tensorflow-lite:2.14.0") {
        exclude(group = "org.tensorflow", module = "tensorflow-lite-api")
    }
    implementation(files("libs/tensorflow-lite-api.jar"))
    implementation("androidx.core:core-ktx:1.19.0")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20240303")
}
