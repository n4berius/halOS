# HTTPS and the network

## The address

Open `http://halos.local`, or the address the machine's display shows. Under **System**, **Network**, you can give the machine a fixed address. If you can't reach halOS there within two minutes, the old address comes back.

## HTTPS

Without HTTPS, others on your network could read what you type and the answers. HTTPS encrypts it. halOS gets a free certificate from Let's Encrypt and renews it.

You need a name from a domain you own, or a free one from DuckDNS. At your DNS provider, point the name to this machine's address on your network. Then choose **Set up** under **System**, **Network**.

Passkeys need HTTPS.

## Don't put it on the internet

halOS is made for your own network. Don't open it to the internet unless you know what you are doing.
