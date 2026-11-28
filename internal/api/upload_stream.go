package api

import (
	"errors"
	"io"
	"os"
	"sync"
	"time"

	"github.com/superuser404notfound/Polyseat/internal/seat"
)

// Unraid accepts 20 MiB requests. Assemble at most one upstream-sized piece
// on the state disk before handing it to the ordinary running/stopped seat writer.
const embedChunk = 16 << 20
const uploadIdle = 2 * time.Minute

type uploadStreams struct {
	mu   sync.Mutex
	open map[string]*uploadStream
}

type uploadStream struct {
	name, path    string
	total, offset int64
	file          *os.File
	busy          bool
	idleSince     time.Time
	timer         *time.Timer
}

type singleUpload struct{ seat.Upload }

func (u *singleUpload) Next() (seat.Upload, error) {
	file := u.Upload
	u.Body = nil
	if file.Body == nil {
		return seat.Upload{}, io.EOF
	}
	return file, nil
}

func (u *uploadStreams) discard(id string, s *uploadStream) {
	delete(u.open, id)
	s.file.Close()
	if s.timer != nil {
		s.timer.Stop()
	}
}

func (u *uploadStreams) acquire(dir, id, name, path string, offset, total int64) (*uploadStream, error) {
	u.mu.Lock()
	defer u.mu.Unlock()
	s := u.open[id]
	if s == nil {
		if offset != 0 || len(u.open) >= 4 {
			return nil, errors.New("upload expired or all upload slots are busy")
		}
		f, err := os.CreateTemp(dir, ".unraid-upload-*")
		if err != nil {
			return nil, err
		}
		// Only the open descriptor remains. A daemon restart reclaims all disk space.
		if err = os.Remove(f.Name()); err != nil {
			f.Close()
			return nil, err
		}
		s = &uploadStream{name: name, path: path, total: total, file: f}
		if u.open == nil {
			u.open = make(map[string]*uploadStream)
		}
		u.open[id] = s
	}
	if s.busy || s.name != name || s.path != path || s.offset != offset || s.total != total {
		return nil, errors.New("upload chunk does not match the expected file and offset")
	}
	s.busy = true
	if s.timer != nil {
		s.timer.Stop()
	}
	return s, nil
}

func (u *uploadStreams) write(dir, id, name string, file seat.Upload, offset, total int64,
	deliver func(seat.Upload, int64, int64) (seat.Received, error)) (result seat.Received, err error) {
	if len(id) != 36 || offset < 0 || offset >= total {
		return result, errors.New("invalid upload ID or offset")
	}
	if _, err = seat.ValidateDropPath(file.Path); err != nil {
		return result, err
	}
	s, err := u.acquire(dir, id, name, file.Path, offset, total)
	if err != nil {
		return result, err
	}
	size := min(int64(embedChunk), total-offset)
	last := size == total-offset
	defer func() {
		u.mu.Lock()
		defer u.mu.Unlock()
		if err != nil || last {
			u.discard(id, s)
			return
		}
		s.offset += size
		s.busy = false
		s.idleSince = time.Now()
		s.timer = time.AfterFunc(uploadIdle, func() {
			u.mu.Lock()
			defer u.mu.Unlock()
			if u.open[id] == s && !s.busy && time.Since(s.idleSince) >= uploadIdle {
				u.discard(id, s)
			}
		})
	}()
	n, err := io.Copy(s.file, io.LimitReader(file.Body, size+1))
	if err != nil {
		return result, err
	}
	if n != size {
		return result, errors.New("upload chunk length differs from the announced size")
	}
	if last || (offset+size)%seat.PieceSize == 0 {
		if _, err = s.file.Seek(0, io.SeekStart); err != nil {
			return result, err
		}
		result, err = deliver(seat.Upload{Path: file.Path, Body: s.file}, offset-offset%seat.PieceSize, total)
		if err != nil {
			return result, err
		}
		if !last {
			if err = s.file.Truncate(0); err != nil {
				return result, err
			}
			if _, err = s.file.Seek(0, io.SeekStart); err != nil {
				return result, err
			}
		}
	}
	result.Bytes = n
	return result, nil
}
