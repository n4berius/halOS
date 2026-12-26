# HTTPS and the network

## The address

Open `http://halos.local`, or the address the machine's display shows. Under **Settings**, **Network and address**, you can give each network port a fixed address. Leave the router empty for a cable that goes straight to another machine.

## The machine's name

**Change name** under **Settings**, **Network and address** renames the machine. `halos.local` then becomes the new name with `.local`, so change it in your bookmarks and apps. The IP address stays the same, and a domain of your own, HTTPS and passkeys keep working.

## Several network ports

Each port is listed with its speed and its MAC address, which your router uses to tell devices apart. **Combine ports** makes two or more work as one:

- **Keep working if one cable fails:** works with any switch or router.
- **More total speed:** your switch must support link aggregation (LACP, 802.3ad), with it turned on for these ports. One download doesn't get faster: several at once do.

**Take apart** gives each port its own address again.

## If a change cuts you off

halOS tries every change of the network first. Press **Keep** within two minutes, or the old settings come back by themselves. They also come back if the machine restarts first. When a fixed address moves the page, opening it there keeps it.

If you still can't reach halOS, the **Network** menu on the machine's display can reset the network: no combined ports, and every address from your router.

## Lead and worker machines

A new address can cut the link between them. See [lead and worker machines](machines.md).

## HTTPS

Without HTTPS, others on your network could read what you type and the answers. HTTPS encrypts it. halOS gets a free certificate from Let's Encrypt and renews it.

You need a name from a domain you own, or a free one from DuckDNS. At your DNS provider, point the name to this machine's address on your network. Then choose **Set up** under **Settings**, **HTTPS**.

Passkeys need HTTPS.

## Behind a reverse proxy

If Caddy, nginx, Traefik or another proxy stands in front of halOS, see [reverse proxies](proxy.md).

## Don't put it on the internet

halOS is made for your own network. Don't open it to the internet unless you know what you are doing.
