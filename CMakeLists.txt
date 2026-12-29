cmake_minimum_required(VERSION 3.22)
project(lumaview VERSION 0.1.0 DESCRIPTION "Fast KDE Plasma / Wayland image viewer with 16-bit color management" LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
set(CMAKE_AUTOMOC ON)
set(CMAKE_AUTORCC ON)

include(GNUInstallDirs)

option(LUMAVIEW_CARGO_OFFLINE "Pass --offline to Cargo" OFF)
option(LUMAVIEW_BUILD_CLI "Build and install headless lumaview-cli utility" ON)

# 1. Qt6 (Core, Gui, Widgets, OpenGL)
find_package(Qt6 6.6 REQUIRED COMPONENTS Core Gui Widgets OpenGL)

# 2. KDE Frameworks 6 (native KXmlGuiWindow, KF6::I18n, KColorSchemeManager, dialogs)
find_package(KF6XmlGui 6.0 REQUIRED)
find_package(KF6ConfigWidgets 6.0 REQUIRED)
find_package(KF6ColorScheme 6.0 REQUIRED)
find_package(KF6CoreAddons 6.0 REQUIRED)
find_package(KF6I18n 6.0 REQUIRED)
find_package(KF6WidgetsAddons 6.0 REQUIRED)

# Compile gettext .po translation catalogs (po/de/lumaview.po -> locale/de/LC_MESSAGES/lumaview.mo)
ki18n_install(po)

# 3. Rust FFI static library (crates/ffi -> liblumaview_ffi.a) & optional lumaview-cli
find_program(CARGO_EXECUTABLE cargo REQUIRED)

if(CMAKE_BUILD_TYPE STREQUAL "Debug")
    set(CARGO_PROFILE_ARGS "")
    set(CARGO_TARGET_SUBDIR "debug")
else()
    set(CARGO_PROFILE_ARGS "--release")
    set(CARGO_TARGET_SUBDIR "release")
endif()

set(CARGO_EXTRA_ARGS "")
if(LUMAVIEW_CARGO_OFFLINE)
    list(APPEND CARGO_EXTRA_ARGS "--offline")
endif()

set(LUMAVIEW_CARGO_TARGET_DIR "${CMAKE_BINARY_DIR}/cargo-target")
set(LUMAVIEW_FFI_LIB "${LUMAVIEW_CARGO_TARGET_DIR}/${CARGO_TARGET_SUBDIR}/liblumaview_ffi.a")
set(LUMAVIEW_CLI_BIN "${LUMAVIEW_CARGO_TARGET_DIR}/${CARGO_TARGET_SUBDIR}/lumaview-cli")

file(GLOB_RECURSE LUMAVIEW_RUST_SOURCES CONFIGURE_DEPENDS
    "${CMAKE_CURRENT_SOURCE_DIR}/Cargo.toml"
    "${CMAKE_CURRENT_SOURCE_DIR}/Cargo.lock"
    "${CMAKE_CURRENT_SOURCE_DIR}/crates/*.rs"
    "${CMAKE_CURRENT_SOURCE_DIR}/crates/*.toml"
    "${CMAKE_CURRENT_SOURCE_DIR}/apps/*.rs"
    "${CMAKE_CURRENT_SOURCE_DIR}/apps/*.toml"
)

if(LUMAVIEW_BUILD_CLI)
    set(CARGO_PKGS -p lumaview-ffi -p lumaview-cli)
    set(CARGO_OUTPUTS "${LUMAVIEW_FFI_LIB}" "${LUMAVIEW_CLI_BIN}")
else()
    set(CARGO_PKGS -p lumaview-ffi)
    set(CARGO_OUTPUTS "${LUMAVIEW_FFI_LIB}")
endif()

add_custom_command(
    OUTPUT ${CARGO_OUTPUTS}
    COMMAND "${CARGO_EXECUTABLE}" build ${CARGO_PKGS} ${CARGO_PROFILE_ARGS} ${CARGO_EXTRA_ARGS} --target-dir "${LUMAVIEW_CARGO_TARGET_DIR}"
    DEPENDS ${LUMAVIEW_RUST_SOURCES}
    WORKING_DIRECTORY "${CMAKE_CURRENT_SOURCE_DIR}"
    COMMENT "Building LumaView Rust core (lumaview-ffi / lumaview-cli)…"
    USES_TERMINAL
)

add_custom_target(lumaview_rust_ffi ALL DEPENDS ${CARGO_OUTPUTS})

# 4. Native KDE Frameworks 6 / Qt6 GUI executable
add_executable(lumaview
    qt-shell/src/main.cpp
    qt-shell/src/AppSettings.h
    qt-shell/src/AppSettings.cpp
    qt-shell/src/ViewportWindow.h
    qt-shell/src/ViewportWindow.cpp
    qt-shell/src/SettingsDialog.h
    qt-shell/src/SettingsDialog.cpp
    qt-shell/src/MainWindow.h
    qt-shell/src/MainWindow.cpp
    qt-shell/resources/lumaview.qrc
)

add_dependencies(lumaview lumaview_rust_ffi)

target_include_directories(lumaview PRIVATE
    "${CMAKE_CURRENT_SOURCE_DIR}/crates/ffi/include"
    "${CMAKE_CURRENT_SOURCE_DIR}/qt-shell/src"
)

target_compile_options(lumaview PRIVATE -Wall -Wextra -Wpedantic)
target_compile_definitions(lumaview PRIVATE LUMAVIEW_VERSION="${PROJECT_VERSION}")

target_link_libraries(lumaview PRIVATE
    "${LUMAVIEW_FFI_LIB}"
    Qt6::Core
    Qt6::Gui
    Qt6::Widgets
    Qt6::OpenGL
    KF6::XmlGui
    KF6::ConfigWidgets
    KF6::ColorScheme
    KF6::CoreAddons
    KF6::I18n
    KF6::WidgetsAddons
    lcms2
    wayland-client
    dl
    pthread
    m
)

# Luma colour schemes (Luma Pro, Luma Studio): copies of LumaPrint's
# apps/lumaprint-kde/resources/color-schemes, made from the egui themes there. The binary finds
# them in share/lumaview next to it (build tree) or above it (installed).
file(GLOB LUMAVIEW_COLOR_SCHEMES CONFIGURE_DEPENDS "${CMAKE_CURRENT_SOURCE_DIR}/qt-shell/resources/color-schemes/*.colors")
foreach(scheme IN LISTS LUMAVIEW_COLOR_SCHEMES)
    get_filename_component(scheme_name "${scheme}" NAME)
    configure_file("${scheme}" "${CMAKE_BINARY_DIR}/share/lumaview/color-schemes/${scheme_name}" COPYONLY)
endforeach()

# 5. Desktop, Icon & AppStream installation rules
install(TARGETS lumaview RUNTIME DESTINATION "${CMAKE_INSTALL_BINDIR}")
install(FILES ${LUMAVIEW_COLOR_SCHEMES} DESTINATION "${CMAKE_INSTALL_DATADIR}/lumaview/color-schemes")
if(LUMAVIEW_BUILD_CLI)
    install(PROGRAMS "${LUMAVIEW_CLI_BIN}" DESTINATION "${CMAKE_INSTALL_BINDIR}")
endif()
install(FILES qt-shell/resources/de.colorcube.lumaview.desktop
        DESTINATION "${CMAKE_INSTALL_DATADIR}/applications")
install(FILES qt-shell/resources/icons/de.colorcube.lumaview.svg
        DESTINATION "${CMAKE_INSTALL_DATADIR}/icons/hicolor/scalable/apps")
install(FILES packaging/de.colorcube.lumaview.metainfo.xml
        DESTINATION "${CMAKE_INSTALL_DATADIR}/metainfo")

