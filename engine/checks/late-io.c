/* Frees the memory for a result while the read still runs, then lets the read
 * end. Windows drops the result; Wine used to end the thread, so that this
 * program never did, see patch 1002.
 * The first read keeps its memory, and has to get its result. */
#include <winsock2.h>
#include <windows.h>
#include <stdio.h>

static struct sockaddr_in address;
static HANDLE go;

static DWORD WINAPI sender( void *arg )
{
    SOCKET s = socket( AF_INET, SOCK_DGRAM, 0 );
    for (;;)
    {
        WaitForSingleObject( go, INFINITE );
        Sleep( 50 );
        sendto( s, "hello", 5, 0, (struct sockaddr *)&address, sizeof(address) );
    }
    return 0;
}

/* Reads, and does nothing but look at the clock, so that the result has to interrupt. */
static BOOL late_read( SOCKET s, OVERLAPPED *result, BOOL gone )
{
    static char data[16];
    WSABUF buffer = { sizeof(data), data };
    DWORD flags = 0, start;

    memset( data, 0, sizeof(data) );
    if (!WSARecv( s, &buffer, 1, NULL, &flags, result, NULL ) || WSAGetLastError() != WSA_IO_PENDING)
        return FALSE;
    if (gone && !VirtualFree( result, 0, MEM_RELEASE )) return FALSE;
    SetEvent( go );
    for (start = GetTickCount(); GetTickCount() - start < 500;) ;
    return !memcmp( data, "hello", 5 );
}

int main(void)
{
    OVERLAPPED *result = VirtualAlloc( NULL, 4096, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE );
    int size = sizeof(address);
    WSADATA wsa;
    SOCKET s;

    WSAStartup( MAKEWORD(2, 2), &wsa );
    s = WSASocketW( AF_INET, SOCK_DGRAM, 0, NULL, 0, WSA_FLAG_OVERLAPPED );
    address.sin_family = AF_INET;
    address.sin_addr.s_addr = htonl( INADDR_LOOPBACK );
    if (bind( s, (struct sockaddr *)&address, size )) return 1;
    getsockname( s, (struct sockaddr *)&address, &size );
    go = CreateEventW( NULL, FALSE, FALSE, NULL );
    CreateThread( NULL, 0, sender, NULL, 0, NULL );

    if (!late_read( s, result, FALSE ) || result->Internal || result->InternalHigh != 5)
    {
        printf( "no result: %lx %lu\n", (long)result->Internal, (long)result->InternalHigh );
        return 1;
    }
    if (!late_read( s, result, TRUE )) return 1;
    printf( "late results are fine\n" );
    return 0;
}
