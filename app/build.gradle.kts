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
        // The wake word model's runtime is 26 MB for each kind of processor. Every phone it is meant for has this one.
        ndk { abiFilters += "arm64-v8a" }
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
            val port = providers.gradleProperty("castPort").orNull?.toInt() ?: 8122
            require(port in 1..65535)
            buildConfigField("int", "CAST_PORT", port.toString())
            applicationIdSuffix = ".debug"
            versionNameSuffix = "-debug"
            ndk { abiFilters += "x86_64" } // the emulator
        }
        release {
            buildConfigField("int", "CAST_PORT", "8122")
            isMinifyEnabled = false
            signingConfig = signingConfigs.findByName("release")
        }
    }
    buildFeatures { compose = true; buildConfig = true }
    testOptions { unitTests { isIncludeAndroidResources = true } }
    // What it finds stops the build (lint.xml says which); a finding that is no fault is marked where it stands, never here.
    lint {
        abortOnError = true
    }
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
    implementation("com.squareup.okhttp3:okhttp:4.12.0")
    implementation("androidx.core:core-ktx:1.19.0")
    implementation("androidx.webkit:webkit:1.18.0")
    implementation("k2-fsa:sherpa-onnx-static-link-onnxruntime:2.0.4@aar")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20240303")
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:1.9.0")
    testImplementation(platform("androidx.compose:compose-bom:2026.12.00"))
    testImplementation("androidx.compose.ui:ui-test-junit4")
    testImplementation("androidx.compose.ui:ui-test-manifest")
    testImplementation("org.robolectric:robolectric:4.18.1")
}

// The Android framework jar Robolectric runs the tests on, for the SDK every test names with @Config(sdk = [34]).
// Gradle resolves it and Robolectric reads it offline from robolectricSdkDir, so no test JVM downloads anything.
// One configuration per SDK: they are versions of one module, and a configuration keeps only one version of it.
fun sdkJar(version: String) = configurations.create("robolectricSdk$version") {
    isCanBeConsumed = false
    isTransitive = false
    defaultDependencies { add(project.dependencies.create("org.robolectric:android-all-instrumented:$version")) }
}
val robolectricSdks = listOf(
    sdkJar("14-robolectric-10818077-i7"), // @Config(sdk = [34])
    sdkJar("11-robolectric-6757853-i7"), // @Config(sdk = [30])
)
val robolectricSdkDir = tasks.register<Sync>("robolectricSdkDir") {
    from(robolectricSdks.map { it })
    into(layout.buildDirectory.dir("robolectric"))
}
// The same runtime for the machine the tests run on: they hear the model that is in the app.
val sherpaHost = configurations.create("sherpaHost") {
    isCanBeConsumed = false
    isTransitive = false
    defaultDependencies { add(project.dependencies.create("k2-fsa:sherpa-onnx-native-lib-linux-x64:2.0.4@jar")) }
}
abstract class Archives @Inject constructor(val operations: ArchiveOperations) // zipTree of the script itself keeps Gradle from caching the task
val sherpaHostDir = tasks.register<Sync>("sherpaHostDir") {
    val archives = objects.newInstance<Archives>().operations
    from(sherpaHost.elements.map { jars -> jars.map { archives.zipTree(it) } }) { include("**/*.so") }
    eachFile { path = name }
    includeEmptyDirs = false
    into(layout.buildDirectory.dir("sherpa"))
}
tasks.withType<Test>().configureEach {
    dependsOn(robolectricSdkDir, sherpaHostDir)
    systemProperty("java.library.path", layout.buildDirectory.dir("sherpa").get().asFile.path)
    // Robolectric's own names: it looks for <artifact>-<version>.jar in this one directory and downloads nothing.
    systemProperty("robolectric.offline", "true")
    systemProperty("robolectric.dependency.dir", layout.buildDirectory.dir("robolectric").get().asFile.path)
}
