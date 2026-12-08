package network

import (
	"context"
	"crypto/hmac"
	"crypto/sha1"
	"encoding/base64"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/pion/webrtc/v4"
)

const payload = "remotedesk-network-probe-v1"
const ack = "remotedesk-network-probe-ack-v1"

// TurnCredential uses Coturn's TURN REST authentication format. The HMAC-SHA1
// construction is mandated by this interoperability protocol, not password storage.
func TurnCredential(secret, label string, expires time.Time) (string, string) {
	user := fmt.Sprintf("%d:%s", expires.Unix(), label)
	mac := hmac.New(sha1.New, []byte(secret))
	_, _ = mac.Write([]byte(user))
	return user, base64.StdEncoding.EncodeToString(mac.Sum(nil))
}

type Result struct {
	Local  string
	Remote string
	RTT    time.Duration
}

func gather(ctx context.Context, pc *webrtc.PeerConnection, desc webrtc.SessionDescription) error {
	done := webrtc.GatheringCompletePromise(pc)
	if err := pc.SetLocalDescription(desc); err != nil {
		return err
	}
	select {
	case <-done:
		return nil
	case <-ctx.Done():
		return ctx.Err()
	}
}

// Run exchanges a single fixed diagnostic message between two local peers.
// It does not expose a listener, accept arbitrary remote SDP or process input/media.
func Run(ctx context.Context, configA, configB webrtc.Configuration) (Result, error) {
	var result Result
	ctx, cancel := context.WithTimeout(ctx, 20*time.Second)
	defer cancel()
	a, err := webrtc.NewPeerConnection(configA)
	if err != nil {
		return result, err
	}
	defer a.Close()
	b, err := webrtc.NewPeerConnection(configB)
	if err != nil {
		return result, err
	}
	defer b.Close()
	ready := make(chan struct{}, 1)
	received := make(chan string, 1)
	b.OnDataChannel(func(d *webrtc.DataChannel) {
		if d.Label() != "diagnostic" {
			_ = d.Close()
			return
		}
		d.OnMessage(func(m webrtc.DataChannelMessage) {
			if m.IsString && string(m.Data) == payload {
				_ = d.SendText(ack)
			}
		})
	})
	d, err := a.CreateDataChannel("diagnostic", nil)
	if err != nil {
		return result, err
	}
	d.OnOpen(func() {
		select {
		case ready <- struct{}{}:
		default:
		}
	})
	d.OnMessage(func(m webrtc.DataChannelMessage) {
		if m.IsString && len(m.Data) <= 64 {
			select {
			case received <- string(m.Data):
			default:
			}
		}
	})
	offer, err := a.CreateOffer(nil)
	if err != nil {
		return result, err
	}
	if err = gather(ctx, a, offer); err != nil {
		return result, fmt.Errorf("offer gathering: %w", err)
	}
	if err = b.SetRemoteDescription(*a.LocalDescription()); err != nil {
		return result, err
	}
	answer, err := b.CreateAnswer(nil)
	if err != nil {
		return result, err
	}
	if err = gather(ctx, b, answer); err != nil {
		return result, fmt.Errorf("answer gathering: %w", err)
	}
	if err = a.SetRemoteDescription(*b.LocalDescription()); err != nil {
		return result, err
	}
	select {
	case <-ready:
	case <-ctx.Done():
		return result, fmt.Errorf("data channel: %w", ctx.Err())
	}
	start := time.Now()
	if err = d.SendText(payload); err != nil {
		return result, err
	}
	select {
	case v := <-received:
		if v != ack {
			return result, errors.New("invalid diagnostic acknowledgement")
		}
	case <-ctx.Done():
		return result, fmt.Errorf("diagnostic acknowledgement: %w", ctx.Err())
	}
	result.RTT = time.Since(start)
	pair, err := a.SCTP().Transport().ICETransport().GetSelectedCandidatePair()
	if err != nil {
		return result, err
	}
	if pair == nil {
		return result, errors.New("ICE did not select a candidate pair")
	}
	result.Local = pair.Local.Typ.String()
	result.Remote = pair.Remote.Typ.String()
	return result, nil
}

// RequireNoRelay checks that a rejected TURN credential cannot produce a relay
// candidate. Gathering must finish, otherwise denial has not been established.
func RequireNoRelay(ctx context.Context, config webrtc.Configuration) error {
	ctx, cancel := context.WithTimeout(ctx, 12*time.Second)
	defer cancel()
	pc, err := webrtc.NewPeerConnection(config)
	if err != nil {
		return err
	}
	defer pc.Close()
	if _, err = pc.CreateDataChannel("diagnostic", nil); err != nil {
		return err
	}
	offer, err := pc.CreateOffer(nil)
	if err != nil {
		return err
	}
	if err = gather(ctx, pc, offer); err != nil {
		return err
	}
	desc := pc.LocalDescription()
	if desc == nil {
		return errors.New("missing local description")
	}
	if strings.Contains(desc.SDP, " typ relay") {
		return errors.New("invalid credential produced relay candidate")
	}
	return nil
}
