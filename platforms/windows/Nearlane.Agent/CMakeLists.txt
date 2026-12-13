cmake_minimum_required(VERSION 3.28)
project(NearlaneAgent LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 23)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

add_executable(Nearlane.Agent WIN32 main.cpp)
target_include_directories(Nearlane.Agent PRIVATE ../../../crates/nearlane-ipc/include)
target_link_directories(Nearlane.Agent PRIVATE ../../../target/release)
target_link_libraries(Nearlane.Agent PRIVATE nearlane_ipc.dll.lib dcomp d3d11 shell32 user32)
