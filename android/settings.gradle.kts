pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
        // morphe-patcher's ARSCLib and smali forks are published on JitPack.
        maven("https://jitpack.io")
    }
}

rootProject.name = "Yamako"
include(":app")
