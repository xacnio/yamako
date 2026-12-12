// Yamako Android app module.
//
// The UI and app logic are the Rust library `libyamako.so` (crates/mp-app),
// built with cargo-ndk into src/main/jniLibs (see scripts/build-android.ps1).
// This module only adds:
//   - gpui-mobile's Java glue (NativeActivity host, pickers, notifications),
//   - our small Java bridge (dev.xacnio.yamako): patcher service, installers,
//   - morphe-patcher, which must run on ART because patch bundles are dex code.

import java.util.Properties

plugins {
    id("com.android.application")
}

val repoRoot = rootProject.projectDir.parentFile

// -Pyamako.abis=x86_64 for the emulator; -Pyamako.split=true for one APK per ABI plus a universal one.
val abis = (project.findProperty("yamako.abis") as String? ?: "arm64-v8a").split(",")
val split = project.findProperty("yamako.split") == "true"

// Single source of truth for the version: [workspace.package] in Cargo.toml.
val cargoVersion: String = Regex("""(?m)^version\s*=\s*"([^"]+)"""")
    .find(repoRoot.resolve("Cargo.toml").readText())!!.groupValues[1]

fun versionCodeOf(v: String): Int {
    val core = v.substringBefore('-').split('.').map { it.toIntOrNull() ?: 0 } + listOf(0, 0, 0)
    val pre = Regex("""\d+$""").find(v.substringAfter('-', ""))?.value?.toIntOrNull()
    // 1.2.3 -> 1020399 ; 1.2.3-dev.4 -> 1020304 (pre-releases sort below the release)
    return core[0] * 1_000_000 + core[1] * 10_000 + core[2] * 100 + (pre ?: 99)
}

// Release signing comes from keystore.properties (never committed) or env vars.
// Self-update only works if every release is signed with the same key.
val signingProps = Properties().apply {
    val f = rootProject.file("keystore.properties")
    if (f.exists()) f.inputStream().use { load(it) }
}
fun signingValue(key: String, env: String): String? =
    signingProps.getProperty(key) ?: System.getenv(env)

android {
    namespace = "dev.xacnio.yamako"
    compileSdk = 36

    defaultConfig {
        applicationId = "dev.xacnio.yamako"
        minSdk = 26
        targetSdk = 36
        versionCode = versionCodeOf(cargoVersion)
        versionName = cargoVersion
        if (!split) ndk { abiFilters += abis }
        manifestPlaceholders["nativeLibraryName"] = "yamako"
    }

    splits {
        abi {
            isEnable = split
            reset()
            include(*abis.toTypedArray())
            isUniversalApk = true
        }
    }

    signingConfigs {
        create("release") {
            val store = signingValue("storeFile", "YAMAKO_KEYSTORE")
            if (store != null) {
                storeFile = file(store)
                storePassword = signingValue("storePassword", "YAMAKO_KEYSTORE_PASSWORD")
                keyAlias = signingValue("keyAlias", "YAMAKO_KEY_ALIAS")
                keyPassword = signingValue("keyPassword", "YAMAKO_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            // R8 off: the patcher and patch bundles rely on reflection and
            // kotlin metadata; shrinking would break bundles loaded at runtime.
            isMinifyEnabled = false
            if (signingValue("storeFile", "YAMAKO_KEYSTORE") != null) {
                signingConfig = signingConfigs.getByName("release")
            }
        }
        debug {
            isJniDebuggable = true
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    sourceSets {
        getByName("main") {
            jniLibs.directories.add("src/main/jniLibs")
            // gpui-mobile Java glue: the core host plus only the packages we use.
            val gpui = repoRoot.resolve("vendor/gpui-mobile/src")
            java.directories.add(gpui.resolve("android/java").path)
            for (pkg in listOf("deeplink", "notifications", "permission_handler", "file_selector")) {
                java.directories.add(gpui.resolve("packages/$pkg/java").path)
            }
        }
    }

    packaging {
        jniLibs {
            // Compressed: the APK is ~13 MB smaller per ABI, extracted on install.
            useLegacyPackaging = true
        }
        resources {
            // ARSCLib ships the Android framework resources it encodes against
            // under frameworks/**: those must stay in the APK.
            excludes += listOf(
                "META-INF/*.version",
                "META-INF/LICENSE*",
                "META-INF/NOTICE*",
                "smali.properties",
                "baksmali.properties",
                "org/antlr/**",
                "kotlin-tooling-metadata.json",
            )
        }
    }

    lint {
        abortOnError = false
        checkReleaseBuilds = false
    }
}

dependencies {
    // gpui-mobile glue
    implementation("androidx.core:core:1.17.0")
    implementation("androidx.core:core-splashscreen:1.0.1")

    // Patching engine (Maven Central). Its ARSCLib/smali forks come from JitPack.
    implementation("io.github.morpheapp:morphe-patcher:2.9.0")

    // Silent installs through Shizuku.
    implementation("dev.rikka.shizuku:api:13.1.5")
    implementation("dev.rikka.shizuku:provider:13.1.5")
}
