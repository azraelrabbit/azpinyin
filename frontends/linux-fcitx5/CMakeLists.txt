cmake_minimum_required(VERSION 3.16)
project(fcitx5-azpinyin VERSION 0.1.0 LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(Fcitx5Core REQUIRED)

include(GNUInstallDirs)

add_library(azpinyin MODULE
    src/ipc_client.cpp
    src/azpinyin.cpp
)

set_target_properties(azpinyin PROPERTIES
    PREFIX ""
    CXX_VISIBILITY_PRESET hidden
    VISIBILITY_INLINES_HIDDEN ON
)

target_link_libraries(azpinyin PRIVATE Fcitx5::Core)
target_compile_options(azpinyin PRIVATE -Wall -Wextra -Wno-unused-parameter)

if(DEFINED FCITX_INSTALL_ADDONDIR)
    set(AZPINYIN_ADDON_DIR "${FCITX_INSTALL_ADDONDIR}")
else()
    set(AZPINYIN_ADDON_DIR "${CMAKE_INSTALL_LIBDIR}/fcitx5")
endif()

if(DEFINED FCITX_INSTALL_ADDONCONFIGDIR)
    set(AZPINYIN_ADDON_CONFIG_DIR "${FCITX_INSTALL_ADDONCONFIGDIR}")
else()
    set(AZPINYIN_ADDON_CONFIG_DIR "${CMAKE_INSTALL_DATADIR}/fcitx5/addon")
endif()

if(DEFINED FCITX_INSTALL_DATADIR)
    set(AZPINYIN_IM_DIR "${FCITX_INSTALL_DATADIR}/fcitx5/inputmethod")
else()
    set(AZPINYIN_IM_DIR "${CMAKE_INSTALL_DATADIR}/fcitx5/inputmethod")
endif()

install(TARGETS azpinyin DESTINATION "${AZPINYIN_ADDON_DIR}")
install(FILES data/azpinyin-addon.conf
    DESTINATION "${AZPINYIN_ADDON_CONFIG_DIR}"
    RENAME azpinyin.conf
)
install(FILES data/azpinyin.conf
    DESTINATION "${AZPINYIN_IM_DIR}"
    RENAME azpinyin.conf
)
