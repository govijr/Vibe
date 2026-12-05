// vibe-tailnet gives Vibe Host a private HTTPS address on the user's tailnet.
package main

import (
	"context"
	"flag"
	"fmt"
	"log"
	"net/http"
	"net/http/httputil"
	"net/url"
	"os"
	"syscall"
	"time"

	"tailscale.com/tsnet"
)

func main() {
	port := flag.Int("port", 47821, "Vibe Host loopback port")
	dir := flag.String("state", "", "Private Tailscale state directory")
	name := flag.String("hostname", "vibe", "Tailnet device name")
	parent := flag.Int("parent", 0, "Exit when the Vibe Host process exits")
	urlFile := flag.String("url-file", "", "Where to write the HTTPS address, or \"login URL\" while sign-in is needed")
	flag.Parse()
	if *parent > 0 {
		go func() {
			for range time.Tick(time.Second) {
				if err := syscall.Kill(*parent, 0); err == syscall.ESRCH {
					os.Exit(0)
				}
			}
		}()
	}
	if *port < 1 || *port > 65535 || *dir == "" || flag.NArg() != 0 {
		log.Fatal("Specify a valid port and a private state directory")
	}
	node := &tsnet.Server{Dir: *dir, Hostname: *name, UserLogf: log.Printf}
	defer node.Close()
	// Start first: ListenTLS waits until the node is signed in, and the
	// desktop needs the sign-in link before then.
	if err := node.Start(); err != nil {
		log.Fatal(err)
	}
	if *urlFile != "" {
		go report(node, *urlFile)
	}
	listener, err := node.ListenTLS("tcp", ":443")
	if err != nil {
		// Tell the desktop why, then exit; Vibe Host starts the helper again.
		if *urlFile != "" {
			_ = os.WriteFile(*urlFile, []byte("error "+err.Error()+"\n"), 0o600)
		}
		log.Fatal(err)
	}
	target := &url.URL{Scheme: "http", Host: fmt.Sprintf("127.0.0.1:%d", *port)}
	proxy := &httputil.ReverseProxy{Rewrite: func(request *httputil.ProxyRequest) {
		request.SetURL(target)
	}}
	routes := http.NewServeMux()
	routes.Handle("/v1/", proxy)
	server := &http.Server{
		Handler: routes, ReadHeaderTimeout: 5 * time.Second,
		ReadTimeout: 15 * time.Second, IdleTimeout: 30 * time.Second,
	}
	log.Printf("Vibe Host HTTPS is listening on your tailnet as %s", *name)
	log.Fatal(server.Serve(listener))
}

// report keeps urlFile current so the desktop can show the phone address,
// or the sign-in link on first run.
func report(node *tsnet.Server, urlFile string) {
	client, err := node.LocalClient()
	if err != nil {
		log.Print(err)
		return
	}
	last := ""
	for ; ; time.Sleep(time.Second) {
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		status, err := client.Status(ctx)
		cancel()
		if err != nil {
			continue
		}
		text := ""
		switch {
		case status.BackendState == "Running" && len(status.CertDomains) > 0:
			text = "https://" + status.CertDomains[0]
		case status.AuthURL != "":
			text = "login " + status.AuthURL
		}
		if text != last {
			if err := os.WriteFile(urlFile, []byte(text+"\n"), 0o600); err == nil {
				last = text
			}
		}
	}
}
