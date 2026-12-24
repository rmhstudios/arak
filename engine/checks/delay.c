/* A window that turns from black to white and back with every key press, drawn
 * the way a game does it: read the input, draw, show, always at the pace of
 * the screen. `hand.swift delay` measures how long a key takes to show.
 *
 * delay.exe gl|d3d11|d3d11-1 [SECONDS [FILE]]
 *
 * -1: with one frame in advance. FILE appears once the window does. */
#define COBJMACROS
#define INITGUID
#include <windows.h>
#include <d3d11.h>
#include <GL/gl.h>
#include <stdio.h>
#include <string.h>

static int lit, closed;
static unsigned moves;

static LRESULT CALLBACK handle(HWND window, UINT message, WPARAM w, LPARAM l)
{
    switch (message)
    {
    case WM_KEYDOWN:
        if (!(l & (1 << 30))) lit = !lit;
        return 0;
    case WM_INPUT:
        moves++;
        break;
    case WM_CLOSE:
        closed = 1;
        return 0;
    }
    return DefWindowProcA(window, message, w, l);
}

/* A game does not only clear the screen. This keeps both processors busy for a
 * small part of the frame. */
static void think(void)
{
    LARGE_INTEGER from, now, rate;
    QueryPerformanceFrequency(&rate);
    QueryPerformanceCounter(&from);
    do QueryPerformanceCounter(&now);
    while (now.QuadPart - from.QuadPart < rate.QuadPart / 500);
}

static void pump(void)
{
    MSG message;
    while (PeekMessageA(&message, NULL, 0, 0, PM_REMOVE)) DispatchMessageA(&message);
}

static int fail(const char *what, HRESULT code)
{
    printf("%s failed: %08lx\n", what, (unsigned long)code);
    return 1;
}

int main(int argc, char **argv)
{
    const char *with = argc > 1 ? argv[1] : "";
    const DWORD length = (argc > 2 ? atoi(argv[2]) : 30) * 1000;
    const int gl = !strcmp(with, "gl");
    WNDCLASSA class = {.style = CS_OWNDC, .lpfnWndProc = handle, .lpszClassName = "delay"};
    RAWINPUTDEVICE mouse = {1, 2, 0, NULL};
    IDXGISwapChain *chain = NULL;
    ID3D11Device *device = NULL;
    ID3D11DeviceContext *context = NULL;
    ID3D11Texture2D *back = NULL;
    ID3D11RenderTargetView *target = NULL;
    unsigned frames = 0;
    DWORD start;
    HWND window;
    HRESULT hr;
    HDC dc;

    if (!gl && strncmp(with, "d3d11", 5)) return printf("delay.exe gl|d3d11|d3d11-1 [SECONDS [FILE]]\n"), 2;
    SetProcessDPIAware();
    class.hInstance = GetModuleHandleA(NULL);
    class.hCursor = LoadCursorA(NULL, (const char *)IDC_ARROW);
    RegisterClassA(&class);
    /* The whole screen without a frame, like most games. */
    window = CreateWindowExA(0, "delay", "arak delay", WS_POPUP | WS_VISIBLE, 0, 0,
                             GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN),
                             NULL, NULL, class.hInstance, NULL);
    SetForegroundWindow(window);
    mouse.hwndTarget = window;
    RegisterRawInputDevices(&mouse, 1, sizeof(mouse));
    dc = GetDC(window);

    if (gl)
    {
        PIXELFORMATDESCRIPTOR format = {
            .nSize = sizeof(format), .nVersion = 1,
            .dwFlags = PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
            .cColorBits = 32, .cDepthBits = 24};
        BOOL (WINAPI *interval)(int);
        SetPixelFormat(dc, ChoosePixelFormat(dc, &format), &format);
        wglMakeCurrent(dc, wglCreateContext(dc));
        interval = (void *)wglGetProcAddress("wglSwapIntervalEXT");
        if (!interval || !interval(1)) return fail("wglSwapIntervalEXT", GetLastError());
        printf("drawn by %s\n", glGetString(GL_RENDERER));
    }
    else
    {
        DXGI_SWAP_CHAIN_DESC desc = {
            .BufferDesc = {.Format = DXGI_FORMAT_R8G8B8A8_UNORM}, .SampleDesc = {1, 0},
            .BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT, .BufferCount = 2,
            .OutputWindow = window, .Windowed = TRUE, .SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD};
        hr = D3D11CreateDeviceAndSwapChain(NULL, D3D_DRIVER_TYPE_HARDWARE, NULL, 0, NULL, 0,
                                           D3D11_SDK_VERSION, &desc, &chain, &device, NULL, &context);
        if (FAILED(hr)) return fail("D3D11CreateDeviceAndSwapChain", hr);
        if (!strcmp(with, "d3d11-1"))
        {
            IDXGIDevice1 *dxgi;
            ID3D11Device_QueryInterface(device, &IID_IDXGIDevice1, (void **)&dxgi);
            IDXGIDevice1_SetMaximumFrameLatency(dxgi, 1);
            IDXGIDevice1_Release(dxgi);
        }
        IDXGISwapChain_GetBuffer(chain, 0, &IID_ID3D11Texture2D, (void **)&back);
        hr = ID3D11Device_CreateRenderTargetView(device, (ID3D11Resource *)back, NULL, &target);
        if (FAILED(hr)) return fail("CreateRenderTargetView", hr);
    }
    if (argc > 3)
    {
        FILE *ready = fopen(argv[3], "w");
        if (ready) fclose(ready);
    }

    start = GetTickCount();
    while (!closed && GetTickCount() - start < length)
    {
        float shade, colour[4];
        pump();
        shade = lit ? 1 : 0;
        think();
        if (gl)
        {
            glClearColor(shade, shade, shade, 1);
            glClear(GL_COLOR_BUFFER_BIT);
            SwapBuffers(dc);
        }
        else
        {
            colour[0] = colour[1] = colour[2] = shade;
            colour[3] = 1;
            ID3D11DeviceContext_OMSetRenderTargets(context, 1, &target, NULL);
            ID3D11DeviceContext_ClearRenderTargetView(context, target, colour);
            hr = IDXGISwapChain_Present(chain, 1, 0);
            if (FAILED(hr)) return fail("Present", hr);
        }
        frames++;
    }
    printf("%u frames and %u mouse moves in %lu ms\n", frames, moves, GetTickCount() - start);
    return 0;
}
