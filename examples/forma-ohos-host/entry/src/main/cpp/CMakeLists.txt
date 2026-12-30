cmake_minimum_required(VERSION 3.5.0)
project(forma_ohos_host LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

add_library(forma_ohos_host SHARED
    forma_xcomponent_napi.cpp
)

target_compile_options(forma_ohos_host PRIVATE
    -Os
    -fno-exceptions
    -fno-rtti
    -ffunction-sections
    -fdata-sections
    -Wall
    -Wextra
    -Werror
    -fPIC
)

target_link_options(forma_ohos_host PRIVATE
    -nostdlib++
    -Wl,--gc-sections
)

target_link_libraries(forma_ohos_host PUBLIC
    libace_ndk.z.so
    libace_napi.z.so
    libnative_window.so
    libhilog_ndk.z.so
    dl
)
