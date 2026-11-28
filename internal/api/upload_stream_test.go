package api

import (
	"bytes"
	"io"
	"testing"

	"github.com/superuser404notfound/Polyseat/internal/seat"
)

func TestEmbeddedUploadJoinsChunksBeforeWritingToSeat(t *testing.T) {
	var streams uploadStreams
	dir := t.TempDir()
	id := "d36642f6-9b4f-4db5-a096-115771199cb6"
	data := bytes.Repeat([]byte("a"), embedChunk)
	total := int64(len(data) + 1)
	calls := 0
	deliver := func(file seat.Upload, offset, length int64) (seat.Received, error) {
		calls++
		buf, err := io.ReadAll(file.Body)
		if err != nil || offset != 0 || length != total || len(buf) != len(data)+1 || !bytes.Equal(buf[:len(data)], data) || buf[len(data)] != 'b' {
			t.Fatal("wrong file")
		}
		return seat.Received{Files: 1, Bytes: length}, nil
	}
	write := func(offset int64, b []byte) (seat.Received, error) {
		return streams.write(dir, id, "seat1", seat.Upload{Path: "folder/game", Body: bytes.NewReader(b)}, offset, total, deliver)
	}
	if _, err := write(0, data); err != nil || calls != 0 {
		t.Fatal("first chunk", err)
	}
	if _, err := write(0, data); err == nil {
		t.Fatal("duplicate accepted")
	}
	got, err := write(embedChunk, []byte("b"))
	if err != nil || calls != 1 || got.Files != 1 || got.Bytes != 1 || len(streams.open) != 0 {
		t.Fatal(got, err)
	}
	if _, err := write(0, []byte("short")); err == nil || calls != 1 || len(streams.open) != 0 {
		t.Fatal("partial upload retained")
	}
}
