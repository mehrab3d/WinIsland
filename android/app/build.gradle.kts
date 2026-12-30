plugins {
    id("com.android.application") version "9.1.1"
}

val releaseVersion = "0.3.3"
val (major, minor, patch) = releaseVersion.split(".").map(String::toInt)
require(major in 0..2099 && minor in 0..999 && patch in 0..999)

android {
    namespace = "dev.winisland.receive"
    compileSdk = 36
    defaultConfig {
        applicationId = "dev.winisland.receive"
        minSdk = 29
        targetSdk = 36
        versionCode = major * 1_000_000 + minor * 1_000 + patch
        versionName = releaseVersion
    }
    buildTypes {
        release {
            // Keep the original sideloaded receiver's signing identity. The publishing
            // script checks the public certificate before uploading either asset.
            signingConfig = signingConfigs.getByName("debug")
            isDebuggable = false
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}
dependencies {
    implementation("androidx.core:core:1.16.0")
    implementation("androidx.activity:activity:1.10.1")
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
    implementation("com.google.zxing:core:3.5.3")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20240303")
}
